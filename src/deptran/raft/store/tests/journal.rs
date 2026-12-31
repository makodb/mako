use raft_store::{
    base::{Base, MemBase},
    journal::{decode_command, encode_command, Journal},
    Hard, Identity, Record,
};
const ID: Identity = Identity {
    site: 1,
    partition: 7,
    fingerprint: 77,
    format: 0x524c_0001,
};
fn record(index: u64, commit: u64, bytes: &[u8]) -> Record<Vec<u8>> {
    Record {
        hard: Some(Hard {
            term: 1,
            vote: u16::MAX,
            commit,
        }),
        replace_from: Some(index),
        entries: vec![(1, encode_command(Some(bytes)))],
        ..Record::default()
    }
}
#[test]
fn same_log_bytes_preserve_local_and_replicated_committed_prefixes() {
    let local = MemBase::new();
    let raft = MemBase::new();
    let mut a = Journal::create(Box::new(local.clone()), &ID, b"local").unwrap();
    let mut b = Journal::create(Box::new(raft.clone()), &ID, b"raft").unwrap();
    a.persist(record(1, 1, b"prepare")).unwrap();
    b.persist(record(1, 0, b"prepare")).unwrap();
    assert_eq!(local.scan(b"e").unwrap(), raft.scan(b"e").unwrap());
    assert_eq!(b.state.hard.commit, 0, "append is not commit");
    b.persist(Record {
        hard: Some(Hard {
            term: 1,
            vote: 3,
            commit: 1,
        }),
        ..Record::default()
    })
    .unwrap();
    local.crash();
    raft.crash();
    let a = Journal::open(Box::new(local.clone()), &ID, b"local").unwrap();
    let b = Journal::open(Box::new(raft.clone()), &ID, b"raft").unwrap();
    assert_eq!(a.state.entries, b.state.entries);
    assert_eq!(b.state.hard.commit, 1);
    assert!(Journal::open(Box::new(raft), &ID, b"local").is_err());
}
#[test]
fn uncertain_batch_fences_until_recovery_and_never_acknowledges_unsynced_data() {
    for budget in 0..=2 {
        let base = MemBase::new();
        let mut log = Journal::create(Box::new(base.clone()), &ID, b"local").unwrap();
        base.set_budget(Some(budget));
        let saved = log.persist(record(1, 1, b"decide")).is_ok();
        assert_eq!(saved, budget == 2);
        if !saved {
            assert!(log.persist(record(1, 1, b"changed")).is_err());
        }
        base.crash();
        let reopened = Journal::open(Box::new(base), &ID, b"local").unwrap();
        assert_eq!(reopened.state.hard.commit, u64::from(saved));
    }
}

#[test]
fn checkpoint_barrier_persists_the_cut_and_its_reference_together() {
    use raft_store::{base::Op, SnapRef};
    use std::io;

    // Model the async journal policy. A process exit alone would leave
    // recently written WAL bytes in the kernel's page cache.
    struct Async(MemBase);
    impl Base for Async {
        fn write(&mut self, ops: &[Op]) -> io::Result<()> {
            self.0.write(ops)
        }
        fn persist(&mut self, ops: &[Op]) -> io::Result<()> {
            self.write(ops)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
        fn get(&self, key: &[u8]) -> io::Result<Option<Vec<u8>>> {
            self.0.get(key)
        }
        fn scan(&self, prefix: &[u8]) -> io::Result<Vec<(Vec<u8>, Vec<u8>)>> {
            self.0.scan(prefix)
        }
    }
    let cut = |index| Record {
        snapshot: Some(SnapRef {
            index,
            term: 1,
            image: Some(format!("{index}-1.img")),
            keep: true,
        }),
        ..Record::default()
    };
    for succeeds in [false, true] {
        let base = MemBase::new();
        let mut log = Journal::create(Box::new(Async(base.clone())), &ID, b"local").unwrap();
        log.persist(record(1, 1, b"one")).unwrap();
        log.persist(cut(1)).unwrap();
        log.persist(record(2, 2, b"two")).unwrap();
        log.persist(record(3, 2, b"uncommitted")).unwrap();
        log.flush().unwrap();
        log.persist(cut(2)).unwrap();
        base.set_budget(Some(u64::from(succeeds)));
        assert_eq!(log.checkpoint_barrier().is_ok(), succeeds);
        base.crash();
        if !succeeds {
            // The base is writable again, but this journal is fenced.
            assert!(log.persist(record(4, 4, b"unsafe")).is_err());
            assert!(log.checkpoint_barrier().is_err());
        }
        let recovered = Journal::open(Box::new(base), &ID, b"local").unwrap();
        let index = if succeeds { 2 } else { 1 };
        assert_eq!(recovered.state.snap_index, index);
        assert_eq!(recovered.state.image, Some(format!("{index}-1.img")));
        assert_eq!(recovered.state.hard.commit, 2);
        let entries = [
            (1, encode_command(Some(b"two"))),
            (1, encode_command(Some(b"uncommitted"))),
        ];
        assert_eq!(recovered.state.entries, entries[(index - 1) as usize..]);
    }
}

#[test]
fn malformed_records_cannot_change_authority_or_committed_history() {
    let base = MemBase::new();
    let mut log = Journal::create(Box::new(base), &ID, b"raft").unwrap();
    log.persist(record(1, 1, b"commit")).unwrap();
    assert!(log.persist(record(1, 1, b"abort")).is_err());
    assert!(log.persist(record(3, 3, b"gap")).is_err());
    assert!(log.persist(record(2, 3, b"future commit")).is_err());
    assert_eq!(log.sequence, 1);
    log.persist(record(2, 2, b"next")).unwrap();
    assert_eq!(
        decode_command(&log.state.entries[0].1).unwrap(),
        Some(b"commit".as_slice())
    );
}
#[cfg(feature = "rocksdb")]
#[test]
fn both_drivers_use_rocks_wal_without_destructor_flush() {
    use raft_store::journal::RocksLog;
    const CHILD: &str = "MAKO_SHARED_LOG_CHILD";
    if let Some(path) = std::env::var_os(CHILD) {
        let mut log =
            RocksLog::open(std::path::Path::new(&path), ID, b"local", true, true).unwrap();
        log.journal
            .persist(record(1, 1, b"decision survives"))
            .unwrap();
        // Fail the parent test if shutdown runs native exit handlers.
        extern "C" fn unexpected_exit_handler() {
            std::process::abort();
        }
        // SAFETY: the callback lives for the process and cannot unwind.
        assert_eq!(unsafe { libc::atexit(unexpected_exit_handler) }, 0);
        signal_hook::low_level::exit(0);
    }
    let path = std::env::temp_dir().join(format!("shared-rocks-log-{}", std::process::id()));
    assert!(!path.exists());
    assert!(std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "both_drivers_use_rocks_wal_without_destructor_flush"
        ])
        .env(CHILD, &path)
        .status()
        .unwrap()
        .success());
    let log = RocksLog::open(&path, ID, b"local", false, true).unwrap();
    assert_eq!(log.journal.state.hard.commit, 1);
    assert_eq!(
        decode_command(&log.journal.state.entries[0].1).unwrap(),
        Some(b"decision survives".as_slice())
    );
    assert!(!path.join("wal").exists());
    drop(log);
    assert!(RocksLog::open(&path, ID, b"raft", false, true).is_err());
    assert!(RocksLog::open(&path, ID, b"local", false, false).is_err());
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn corrupt_committed_prefix_and_snapshot_bounds_fail_closed() {
    use raft_store::base::{Op, KEY_HARD, KEY_SNAP};
    for snapshot in [false, true] {
        let base = MemBase::new();
        drop(Journal::create(Box::new(base.clone()), &ID, b"local").unwrap());
        let mut raw = base.clone();
        let op = if snapshot {
            let mut bytes = u64::MAX.to_le_bytes().to_vec();
            bytes.extend_from_slice(&0u64.to_le_bytes());
            bytes.extend_from_slice(&[0, 1, 0, b'x']);
            Op::Put(KEY_SNAP.to_vec(), bytes)
        } else {
            let mut bytes = 1u64.to_le_bytes().to_vec();
            bytes.extend_from_slice(&u16::MAX.to_le_bytes());
            bytes.extend_from_slice(&2u64.to_le_bytes());
            Op::Put(KEY_HARD.to_vec(), bytes)
        };
        raw.persist(&[op]).unwrap();
        base.crash();
        assert!(Journal::open(Box::new(base), &ID, b"local").is_err());
    }
}

#[cfg(feature = "rocksdb")]
#[test]
fn format_cutover_preserves_existing_data_and_refuses_concurrent_owners() {
    use raft_store::journal::RocksLog;
    let root = std::env::temp_dir().join(format!("shared-log-refusals-{}", std::process::id()));
    assert!(!root.exists());
    let legacy = root.join("legacy");
    std::fs::create_dir_all(legacy.join("wal")).unwrap();
    let sentinel = legacy.join("wal/retained-segment");
    std::fs::write(&sentinel, b"old log bytes").unwrap();
    for create in [false, true] {
        assert!(RocksLog::open(&legacy, ID, b"raft", create, true).is_err());
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"old log bytes");
        assert!(!legacy.join("base").exists());
    }
    let current = root.join("current");
    assert!(RocksLog::open(&current, ID, b"local", false, true).is_err());
    let mut log = RocksLog::open(&current, ID, b"local", true, true).unwrap();
    assert!(RocksLog::open(&current, ID, b"local", false, true).is_err());
    log.journal
        .persist(record(1, 1, b"retained commit"))
        .unwrap();
    drop(log);
    assert!(RocksLog::open(&current, ID, b"local", true, true).is_err());
    let log = RocksLog::open(&current, ID, b"local", false, true).unwrap();
    assert_eq!(log.journal.state.hard.commit, 1);
    assert_eq!(
        decode_command(&log.journal.state.entries[0].1).unwrap(),
        Some(b"retained commit".as_slice())
    );
    drop(log);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_barrier_cannot_authorize_cleanup_without_the_saved_selector() {
    use raft_store::{
        base::{Op, KEY_SNAP},
        SnapRef,
    };

    for changed in [0, 8, 19] {
        // index, term, same-length image name
        let mut base = MemBase::new();
        let mut log = Journal::create(Box::new(base.clone()), &ID, b"raft").unwrap();
        log.persist(record(1, 1, b"one")).unwrap();
        log.persist(Record {
            snapshot: Some(SnapRef {
                index: 1,
                term: 1,
                image: Some("1-1.img".into()),
                keep: true,
            }),
            ..Record::default()
        })
        .unwrap();
        // Fault the physical selector between the atomic batch and the
        // cleanup barrier. The in-memory journal still has the expected one.
        let mut bytes = base.get(KEY_SNAP).unwrap().unwrap();
        bytes[changed] ^= 2;
        base.persist(&[Op::Put(KEY_SNAP.to_vec(), bytes)]).unwrap();
        assert_eq!(log.state.image.as_deref(), Some("1-1.img"));
        assert!(
            log.checkpoint_barrier().is_err(),
            "trusted memory at offset {changed}"
        );
        assert!(log.persist(record(2, 2, b"unsafe")).is_err());
        assert!(log.checkpoint_barrier().is_err());
    }
}

#[test]
fn a_barrier_before_any_selection_cannot_authorize_cleanup() {
    let base = MemBase::new();
    let mut log = Journal::create(Box::new(base), &ID, b"local").unwrap();
    log.persist(record(1, 1, b"one")).unwrap();
    assert!(log.checkpoint_barrier().is_err());
    assert_eq!(log.state.snap_index, 0);
    assert_eq!(log.state.entries.len(), 1);
}

#[test]
fn streamed_append_rebuilds_every_split_from_the_same_ordered_bytes() {
    let base = MemBase::new();
    let mut log = Journal::create(Box::new(base.clone()), &ID, b"direct").unwrap();
    log.stream();
    let mut expected = Vec::new();
    for index in 1..=16 {
        let term = u64::div_ceil(index, 3);
        let raw = encode_command(Some(&[index as u8; 64]));
        let (result, saved) = log.append(Hard { term, vote: 1, commit: index }, raw.clone());
        result.unwrap();
        assert_eq!(raw, saved);
        assert!(log.state.entries.is_empty());
        assert_eq!(log.view().last(), index);
        expected.push((term, raw));
    }
    let hard = log.state.hard;
    let sequence = log.sequence;
    for split in 0..=expected.len() {
        log.materialize(expected[split..].to_vec()).unwrap();
        assert_eq!(log.state.entries, expected);
        assert_eq!(log.state.hard, hard);
        assert_eq!(log.sequence, sequence);
        log.stream();
    }
    assert!(log.persist(record(1, 16, b"rewrite")).is_err());
    assert_eq!(log.sequence, sequence);
    assert_eq!(log.view().entry(9).unwrap().command(), expected[8].1);
    let key = raft_store::base::entry_key(9);
    let mut end = key.clone();
    end.push(0);
    base.clone().write(&[raft_store::base::Op::DeleteRange(key, end)]).unwrap();
    assert!(log.view().entry(9).is_err());
    assert!(log.materialize(expected[10..].to_vec()).is_err());
    assert!(log.state.entries.is_empty());
    assert!(log.view().streamed());
}

#[test]
fn direct_process_and_power_cuts_obey_every_barrier() {
    // Four steps chosen independently. A reopen keeps every acknowledged
    // atomic batch. A power cut can discard all batches since the last force.
    for mut schedule in 0..4u32.pow(4) {
        let base = MemBase::new();
        let mut log = Journal::create(Box::new(base.clone()), &ID, b"direct").unwrap();
        log.stream();
        let mut expected = Vec::new();
        let mut forced = 0;
        let mut hard = Hard {
            term: 1,
            vote: 1,
            commit: 0,
        };
        for index in 1..=5 {
            let action = if index == 1 {
                3
            } else {
                let action = schedule % 4;
                schedule /= 4;
                action
            };
            hard.commit = index;
            if action == 3 {
                hard.term += 1;
                hard.vote += 1;
            }
            let raw = encode_command(Some(&[index as u8]));
            expected.push((hard.term, raw.clone()));
            // Ordinary, ordinary + explicit barrier, structural, change of
            // authority (must force even when the caller requests deferral).
            log.append_direct(hard, raw, action != 2).0.unwrap();
            if action == 1 {
                log.flush().unwrap();
            }
            if action != 0 {
                forced = expected.len();
            }
        }
        drop(log);
        let killed = Journal::open(Box::new(base.clone()), &ID, b"direct").unwrap();
        assert_eq!(killed.state.entries, expected);
        assert_eq!(killed.state.hard, hard);
        drop(killed);
        base.crash();
        let recovered = Journal::open(Box::new(base), &ID, b"direct").unwrap();
        assert_eq!(recovered.state.entries, expected[..forced]);
        assert_eq!(recovered.state.hard.commit, forced as u64);
        assert_eq!(recovered.state.hard.term, hard.term);
        assert_eq!(recovered.state.hard.vote, hard.vote);
    }
}

#[test]
fn direct_uncertain_commit_returns_the_pinned_bytes_and_fences_retries() {
    for budget in 0..=2 {
        let base = MemBase::new();
        let mut log = Journal::create(Box::new(base.clone()), &ID, b"direct").unwrap();
        log.stream();
        let hard = Hard { term: 1, vote: 1, commit: 1 };
        let raw = encode_command(Some(b"one"));
        base.set_budget(Some(budget));
        let (saved, returned) = log.append(hard, raw.clone());
        assert_eq!(returned, raw);
        assert_eq!(saved.is_ok(), budget == 2);
        if saved.is_err() {
            assert!(log.append(hard, encode_command(Some(b"other"))).0.is_err());
        }
        base.crash();
        let recovered = Journal::open(Box::new(base), &ID, b"direct").unwrap();
        assert_eq!(recovered.state.hard.commit, u64::from(saved.is_ok()));
        if saved.is_ok() {
            assert_eq!(recovered.state.entries, vec![(1, raw)]);
        }
    }
}

#[test]
fn streamed_conversion_never_opens_a_partial_batch_after_a_crash() {
    let source = MemBase::new();
    let mut log = Journal::create(Box::new(source.clone()), &ID, b"direct").unwrap();
    let mut batch = record(1, 1025, b"row");
    batch.entries.resize(1025, (1, encode_command(Some(b"row"))));
    log.persist(batch).unwrap();
    log.enroll([99; 32]).unwrap();
    log.stream();
    // 2 batches, each with write+flush, one intervening and one final flush.
    for budget in 0..=6 {
        let dest = MemBase::new();
        let mut copy = Journal::create(Box::new(dest.clone()), &ID, b"direct").unwrap();
        dest.set_budget(Some(budget));
        let result = log.copy_to(&mut copy);
        assert_eq!(result.is_ok(), budget == 6);
        if result.is_err() {
            assert!(copy.persist(record(1, 1, b"more")).is_err());
        }
        dest.crash();
        let reopened = Journal::open(Box::new(dest.clone()), &ID, b"direct");
        match budget {
            0 | 1 => assert_eq!(reopened.unwrap().sequence, 0),
            2..=4 => assert!(reopened.is_err(), "partial copy accepted with budget {budget}"),
            _ => {
                assert_eq!(reopened.unwrap().state.hard.commit, 1025);
                assert_eq!(source.scan(b"").unwrap(), dest.scan(b"").unwrap());
            }
        }
    }
}

#[test]
fn a_checkpoint_descriptor_and_its_trim_survive_the_same_crashes() {
    let descriptor = [91; 32];
    let markers = || raft_store::journal::CheckpointMarkers {
        previous: None, selected: Some(descriptor),
    };
    for budget in 0..=2 {
        let base = MemBase::new();
        let mut log = Journal::create(Box::new(base.clone()), &ID, b"direct").unwrap();
        log.persist(record(1, 1, b"one")).unwrap();
        log.enroll([90; 32]).unwrap();
        log.stream();
        assert!(log.persist_checkpoint(Record::default(), markers()).is_err());
        assert!(!log.view().enrolled(descriptor).unwrap());
        base.set_budget(Some(budget));
        let result = log.persist_checkpoint(Record {
            snapshot: Some(raft_store::SnapRef {
                index: 1, term: 1, image: Some("1-1.img".into()), keep: true,
            }),
            ..Record::default()
        }, markers());
        assert_eq!(result.is_ok(), budget == 2);
        base.crash();
        let recovered = Journal::open(Box::new(base), &ID, b"direct").unwrap();
        assert!(recovered.view().enrolled([90; 32]).unwrap());
        assert_eq!(recovered.view().enrolled(descriptor).unwrap(), result.is_ok());
        assert_eq!(recovered.state.snap_index, u64::from(result.is_ok()));
        assert_eq!(recovered.state.entries.is_empty(), result.is_ok());
    }
}

#[test]
fn marker_replacement_cannot_retire_an_enrollment_or_precede_the_cut() {
    use raft_store::journal::CheckpointMarkers;
    let checkpoint = |index| Record {
        snapshot: Some(raft_store::SnapRef {
            index, term: 1, image: Some(format!("{index}-1.img")), keep: true,
        }),
        ..Record::default()
    };
    let previous = [21; 32];
    let mut enrollment = previous;
    enrollment[31] += 1;
    for selected in [None, Some([22; 32])] {
        for budget in 0..=2 {
            let base = MemBase::new();
            let mut log = Journal::create(Box::new(base.clone()), &ID, b"direct").unwrap();
            log.enroll(enrollment).unwrap();
            log.persist(record(1, 1, b"one")).unwrap();
            log.persist_checkpoint(checkpoint(1), CheckpointMarkers {
                previous: None, selected: Some(previous),
            }).unwrap();
            log.persist(record(2, 2, b"two")).unwrap();
            base.set_budget(Some(budget));
            let result = log.persist_checkpoint(checkpoint(2), CheckpointMarkers {
                previous: Some(previous), selected,
            });
            assert_eq!(result.is_ok(), budget == 2);
            base.crash();
            let reopened = Journal::open(Box::new(base), &ID, b"direct").unwrap();
            assert!(reopened.view().enrolled(enrollment).unwrap());
            assert_eq!(reopened.state.snap_index, 1 + u64::from(result.is_ok()));
            assert_eq!(reopened.view().enrolled(previous).unwrap(), result.is_err());
            assert_eq!(reopened.view().enrolled([22; 32]).unwrap(), result.is_ok() && selected.is_some());
        }
    }
}
