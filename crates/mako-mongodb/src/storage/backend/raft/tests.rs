use super::*;
use crate::storage::Store;
use bson::{doc, Bson};
use raft_host::Peer;
use std::net::TcpListener;

fn configs(root: &Path) -> Vec<Config> {
    let sockets: Vec<_> = (0..3)
        .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
        .collect();
    let peers: Vec<_> = sockets
        .iter()
        .enumerate()
        .map(|(i, s)| Peer {
            id: i as u16,
            address: s.local_addr().unwrap().to_string(),
            endpoint: String::new(),
        })
        .collect();
    peers
        .iter()
        .map(|p| Config {
            group: 47,
            node: p.id,
            peers: peers.clone(),
            listen: p.address.clone(),
            directory: root.join(format!("raft-{}", p.id)),
            create: true,
            election_timeout: Duration::from_millis(550),
            heartbeat_interval: Duration::from_millis(40),
            rpc_timeout: Duration::from_millis(250),
            max_command_bytes: raft_host::MAX_COMMAND_BYTES,
            ..Config::default()
        })
        .collect()
}

fn open(root: &Path, config: Config) -> Arc<Store> {
    Store::open_group(&root.join(format!("db-{}", config.node)), config).unwrap()
}

fn until<T>(mut check: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(
            start.elapsed() < Duration::from_secs(25),
            "timed out waiting for replica group"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn primary(nodes: &[Option<Arc<Store>>]) -> usize {
    until(|| {
        nodes.iter().position(|node| {
            node.as_ref().is_some_and(|store| {
                let group = store.group().unwrap();
                let status = group.status();
                assert!(status.failure.is_none(), "{status:?}");
                status.is_leader && group.confirm(status.term, Duration::from_secs(2))
            })
        })
    })
}

fn insert(store: &Store, id: i32) -> crate::error::Result<Bson> {
    let mut worker = store.attach_worker()?;
    store.transaction(&mut worker, |tx| {
        tx.insert("orders", "open", &doc! {"_id":id,"price":id})
    })
}

fn verify(nodes: &[Option<Arc<Store>>], id: i32) {
    for node in nodes.iter().flatten() {
        let mut worker = node.attach_worker().unwrap();
        let row = until(|| {
            let status = node.group().unwrap().status();
            assert!(status.failure.is_none(), "{status:?}");
            node.read_transaction(&mut worker, |tx| tx.get("orders", "open", &Bson::Int32(id)))
                .unwrap()
        });
        assert_eq!(row, doc! {"_id":id,"price":id});
    }
}

fn private_rows(nodes: &[Option<Arc<Store>>], create: bool) {
    for (i, node) in nodes.iter().enumerate() {
        let local = node.as_ref().unwrap().member_local().unwrap();
        let mut worker = local.attach_worker().unwrap();
        let row = doc! {"_id":1,"owner":i as i32};
        if create {
            local
                .transaction(&mut worker, |tx| tx.insert("local", "notes", &row))
                .unwrap();
        }
        assert_eq!(
            local
                .read_transaction(&mut worker, |tx| tx.get("local", "notes", &Bson::Int32(1)))
                .unwrap(),
            Some(row)
        );
    }
}

#[test]
#[cfg(feature = "adoption-test-hooks")]
fn stopped_history_application_recovers_the_exact_committed_entry() {
    const CHILD: &str = "MAKO_HISTORY_CRASH_ROOT";
    const LISTEN: &str = "MAKO_HISTORY_CRASH_LISTEN";
    let start = |root: &Path, address: String, create: bool| {
        let mut cfg = configs(root).remove(0);
        cfg.peers.truncate(1);
        cfg.peers[0].address = address.clone();
        cfg.listen = address;
        cfg.create = create;
        let nodes = [Some(open(root, cfg))];
        primary(&nodes);
        nodes.into_iter().next().unwrap().unwrap()
    };
    if let Some(root) = std::env::var_os(CHILD) {
        let root = Path::new(&root);
        let store = start(root, std::env::var(LISTEN).unwrap(), true);
        insert(&store, 1).unwrap();
        let db = &store.group().unwrap().machine.db;
        let mut expected = db.native_clock().unwrap().to_be_bytes().to_vec();
        expected.extend((db.applied().unwrap().index + 1).to_be_bytes());
        std::fs::write(root.join("expected"), expected).unwrap();
        store.maintain_history(Duration::ZERO, true, true).unwrap();
        panic!("history stop missed");
    }
    for step in [
        "mongo-history-ordered",
        "mongo-history-applied",
        "mongo-history-low",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let address = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .to_string();
        let stopped = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact","storage::backend::raft::tests::stopped_history_application_recovers_the_exact_committed_entry","--nocapture"])
            .env(CHILD,root).env(LISTEN,&address).env("STO_ROCKS_ADOPTION_CRASH",step)
            .output().unwrap();
        assert_eq!(
            stopped.status.code(),
            Some(86),
            "{step}: {}",
            String::from_utf8_lossy(&stopped.stderr)
        );
        let store = start(root, address, false);
        let db = &store.group().unwrap().machine.db;
        let ((time, index), receipt) = db.history_evidence().unwrap();
        let expected = std::fs::read(root.join("expected")).unwrap();
        assert_eq!(&expected[..16], time.to_be_bytes(), "{step}");
        assert_eq!(&expected[16..], index.to_be_bytes(), "{step}");
        assert_eq!(receipt.unwrap().1, db.entry_fingerprint(index).unwrap());
        store.maintain_history(Duration::ZERO, true, true).unwrap();
        assert_eq!(db.history_mark(), (time, index));
        insert(&store, 2).unwrap();
        let nodes = [Some(store)];
        verify(&nodes, 1);
        verify(&nodes, 2);
    }
}

#[test]
fn history_mark_survives_a_secondary_read_blank_member_checkpoint_election_and_restart() {
    use crate::storage::{backend::ReadSnapshot, DocumentTransaction};
    use sto_rocksdb::MakoTimestamp;

    fn db(store: &Store) -> &sto_rocksdb::Database {
        &store.group().unwrap().machine.db
    }
    fn write(store: &Store, value: u8) -> MakoTimestamp {
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.advance_replica_time()?;
                tx.inner.put(tx.table, b"\x10probe", &[value])?;
                Ok(())
            })
            .unwrap();
        db(store).native_clock().unwrap()
    }
    fn select(store: &Store, at: MakoTimestamp) -> Option<ReadSnapshot> {
        let mut worker = store.attach_worker().unwrap();
        store
            .read_transaction(&mut worker, |tx| {
                let mut snapshot = tx.capture_read_snapshot()?;
                let ReadSnapshot::Rocks(view) = &mut snapshot else {
                    unreachable!()
                };
                let found = view.select_version(
                    tx.table,
                    DocumentTransaction::REPLICA_TIME,
                    8,
                    |time, _| Ok(time == at),
                )?;
                Ok(found.then_some(snapshot))
            })
            .unwrap()
    }
    fn read(store: &Store, view: &ReadSnapshot) -> u8 {
        let mut worker = store.attach_worker().unwrap();
        store
            .read_transaction(&mut worker, |tx| {
                tx.with_read_snapshot(view, |tx| {
                    Ok(tx.inner.get_read_only(tx.table, b"\x10probe")?.unwrap()[0])
                })
            })
            .unwrap()
    }
    fn compact(store: &Store) {
        let db = db(store);
        db.refresh_history().unwrap();
        db.flush_history().unwrap();
        db.disk_usage(store.table)
            .unwrap()
            .compact_range(&[], &[255])
            .unwrap();
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut configs = configs(root);
    let mut nodes = std::thread::scope(|scope| {
        let first = scope.spawn(|| open(root, configs[0].clone()));
        let second = open(root, configs[1].clone());
        [Some(first.join().unwrap()), Some(second), None]
    });
    let leader = primary(&nodes);
    let source = nodes[leader].as_ref().unwrap();
    let secondary = nodes[1 - leader].as_ref().unwrap();
    let old = write(source, 1);
    until(|| (db(secondary).native_clock().unwrap() == old).then_some(()));
    let current = {
        let mut worker = secondary.attach_worker().unwrap();
        secondary
            .read_transaction(&mut worker, |tx| tx.capture_read_snapshot())
            .unwrap()
    };
    let next = write(source, 2);
    until(|| (db(secondary).native_clock().unwrap() == next).then_some(()));
    let held = select(secondary, old).unwrap();
    assert_eq!(read(secondary, &held), 1);
    source
        .maintain_history(Duration::ZERO, true, false)
        .unwrap();
    let mark = db(source).history_evidence().unwrap();
    assert_eq!(mark.0 .0, next);
    assert_eq!(mark.0 .1, db(source).applied().unwrap().index);
    assert_eq!(
        mark.1.unwrap().1,
        db(source).entry_fingerprint(mark.0 .1).unwrap()
    );
    until(|| (db(secondary).history_evidence().unwrap() == mark).then_some(()));
    // A secondary's clock, setting and open cursor must not change the
    // ordered mark. Only its local physical low waits for this cursor.
    secondary
        .maintain_history(Duration::from_secs(3600), false, true)
        .unwrap();
    compact(secondary);
    assert_eq!(read(secondary, &held), 1);
    assert!(select(secondary, old).is_none());
    drop(held);
    compact(secondary);
    assert_eq!(read(secondary, &current), 1);
    drop(current);
    for store in nodes.iter().flatten() {
        compact(store);
        store.group().unwrap().checkpoint().unwrap();
        assert_eq!(store.group().unwrap().status().checkpoint.index, mark.0 .1);
    }
    let after = write(source, 3);
    // The last configured voter has never opened a database. The log no
    // longer contains bootstrap or the decisions preceding this checkpoint.
    nodes[2] = Some(open(root, configs[2].clone()));
    for config in &mut configs {
        config.create = false;
    }
    for store in nodes.iter().flatten() {
        until(|| (db(store).native_clock().unwrap() == after).then_some(()));
        assert_eq!(db(store).history_evidence().unwrap(), mark);
        assert!(select(store, old).is_none());
        assert_eq!(read(store, &select(store, next).unwrap()), 2);
    }
    assert_eq!(
        nodes[2]
            .as_ref()
            .unwrap()
            .group()
            .unwrap()
            .status()
            .checkpoint
            .index,
        mark.0 .1
    );
    drop(nodes[leader].take());
    let elected = primary(&nodes);
    let promoted = nodes[elected].as_ref().unwrap();
    promoted
        .maintain_history(Duration::from_secs(3600), true, false)
        .unwrap();
    assert_eq!(db(promoted).history_evidence().unwrap(), mark);
    promoted
        .maintain_history(Duration::ZERO, true, false)
        .unwrap();
    let advanced = db(promoted).history_evidence().unwrap();
    assert_eq!(advanced.0 .0, after);
    assert!(advanced.0 .1 > mark.0 .1);
    assert!(advanced.1.unwrap().0 > mark.1.unwrap().0);
    nodes[leader] = Some(open(root, configs[leader].clone()));
    for store in nodes.iter().flatten() {
        until(|| (db(store).history_evidence().unwrap() == advanced).then_some(()));
    }
    drop(nodes);
    let restored: Vec<_> = configs
        .into_iter()
        .map(|config| Some(open(root, config)))
        .collect();
    let leader = primary(&restored);
    for store in restored.iter().flatten() {
        assert_eq!(db(store).history_evidence().unwrap(), advanced);
        assert!(select(store, next).is_none());
        assert_eq!(read(store, &select(store, after).unwrap()), 3);
    }
    assert!(write(restored[leader].as_ref().unwrap(), 4) > after);
}

#[test]
fn quorum_replicates_documents_across_failover_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut configs = configs(root);
    let mut nodes: Vec<Option<Arc<Store>>> = std::thread::scope(|scope| {
        let workers: Vec<_> = configs
            .iter()
            .cloned()
            .map(|cfg| scope.spawn(move || open(root, cfg)))
            .collect();
        workers
            .into_iter()
            .map(|w| Some(w.join().unwrap()))
            .collect()
    });
    for config in &mut configs {
        config.create = false;
    }
    private_rows(&nodes, true);
    let leader = primary(&nodes);
    let original = nodes[leader].as_ref().unwrap();
    let term = original.group().unwrap().term();
    insert(original, 1).unwrap();
    verify(&nodes, 1);
    let follower = nodes[(leader + 1) % nodes.len()].as_ref().unwrap();
    assert_eq!(insert(follower, 2).unwrap_err().code, 189);
    drop(nodes[leader].take());
    let next = primary(&nodes);
    let promoted = nodes[next].as_ref().unwrap();
    assert!(promoted.group().unwrap().term() > term);
    insert(promoted, 2).unwrap();
    verify(&nodes, 2);
    // Compact every surviving voter's log, so the returning peer must
    // install a real document-store checkpoint before applying the suffix.
    let untrimmed = promoted
        .group()
        .unwrap()
        .machine
        .db
        .entry_history()
        .unwrap();
    for survivor in nodes.iter().flatten() {
        let group = survivor.group().unwrap();
        for entry in &untrimmed {
            assert_eq!(
                group
                    .machine
                    .db
                    .entry_fingerprint(entry.position.index)
                    .unwrap(),
                entry.fingerprint
            );
        }
        assert!(group.checkpoint_due(u64::MAX, 1));
        group.checkpoint().unwrap();
        assert!(!group.checkpoint_due(1, 1));
    }
    let cut = promoted.group().unwrap().status().checkpoint;
    assert!(cut.index > 0);
    insert(promoted, 4).unwrap();
    verify(&nodes, 4);
    nodes[leader] = Some(open(root, configs[leader].clone()));
    // Poll from the moment the voter reopens, including while its old
    // generation is replaced. No read should return a certification error.
    verify(&nodes, 2);
    verify(&nodes, 4);
    let group = nodes[leader].as_ref().unwrap().group().unwrap();
    until(|| {
        let status = group.status();
        assert!(status.failure.is_none(), "{status:?}");
        (status.checkpoint.index >= cut.index).then_some(())
    });
    assert_eq!(group.status().checkpoint, cut);
    let reference = group.machine.db.entry_history().unwrap();
    assert_eq!(reference[0].position, storage_position(cut));
    assert_eq!(
        reference[0].fingerprint,
        untrimmed[cut.index as usize - 1].fingerprint
    );
    for node in nodes.iter().flatten() {
        let db = &node.group().unwrap().machine.db;
        assert_eq!(
            db.entry_history().unwrap()[0].position,
            storage_position(cut)
        );
        if cut.index > 1 {
            assert!(db.entry_fingerprint(cut.index - 1).is_err());
        }
        for entry in &reference {
            assert_eq!(
                db.entry_fingerprint(entry.position.index).unwrap(),
                entry.fingerprint
            );
        }
    }
    private_rows(&nodes, false);
    drop(nodes);
    let reopen = configs[leader].clone();
    let restored: Vec<_> = configs
        .into_iter()
        .map(|cfg| Some(open(root, cfg)))
        .collect();
    verify(&restored, 1);
    verify(&restored, 2);
    verify(&restored, 4);
    private_rows(&restored, false);
    let next = primary(&restored);
    insert(restored[next].as_ref().unwrap(), 3).unwrap();
    verify(&restored, 3);
    drop(restored);
    let db = root.join(format!("db-{leader}"));
    std::fs::rename(db.join("member-local"), db.join("retained")).unwrap();
    let error = Store::open_group(&db, reopen)
        .err()
        .expect("private data is missing");
    assert_eq!(error.code, 2);
    assert!(!db.join("member-local").exists());
}

#[test]
fn trimmed_membership_receipt_distinguishes_two_copies_of_a_voter() {
    use std::{fs, os::unix::fs::symlink};

    fn copy(from: &Path, to: &Path) {
        fs::create_dir(to).unwrap();
        for e in fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            let dest = to.join(e.file_name());
            let kind = e.file_type().unwrap();
            if kind.is_dir() {
                copy(&e.path(), &dest);
            } else if kind.is_symlink() {
                symlink(fs::read_link(e.path()).unwrap(), dest).unwrap();
            } else {
                fs::copy(e.path(), dest).unwrap();
            }
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    let mut cfg = configs(dir.path()).remove(0);
    let learners = cfg.peers.split_off(1);
    cfg.directory = a.join("raft");
    let voter = Store::open_group(&a, cfg.clone()).unwrap();
    insert(&voter, 42).unwrap();
    drop(voter);
    copy(&a, &b);
    cfg.create = false;
    let mut cuts = Vec::new();
    for (path, learner) in [&a, &b].into_iter().zip(learners) {
        cfg.directory = path.join("raft");
        let voter = Store::open_group(path, cfg.clone()).unwrap();
        primary(&[Some(Arc::clone(&voter))]);
        let group = voter.group().unwrap();
        let status = group.status();
        let proposal = group
            .host
            .change_membership_at(
                status.term,
                status.membership.index,
                raft_host::MembershipChange::AddLearner(learner.clone()),
            )
            .unwrap();
        assert_eq!(proposal.wait(PROPOSAL_TIMEOUT), ProposalStatus::Applied);
        let p = until(|| {
            let status = group.status();
            (status.membership.learners == [learner.clone()]
                && status.applied.index == status.membership.index)
                .then_some(status.applied)
        });
        group.checkpoint().unwrap();
        assert_eq!(group.status().checkpoint, p);
        cuts.push((p, group.machine.db.entry_fingerprint(p.index).unwrap()));
    }
    assert_eq!(cuts[0].0, cuts[1].0);
    assert_ne!(cuts[0].1, cuts[1].1);
    let error = Store::open_group(&a, cfg.clone())
        .err()
        .expect("fork at cut");
    assert_eq!(error.code, 301, "{error}");
    assert!(
        error.to_string().contains("journal history mismatch"),
        "{error}"
    );
    cfg.directory = a.join("raft");
    verify(&[Some(Store::open_group(&a, cfg).unwrap())], 42);
}

use std::{collections::BTreeMap, fs, os::unix::fs::MetadataExt, path::PathBuf};

fn files(path: &Path, all: &mut BTreeMap<PathBuf, (u64, i64, i64)>) {
    let m = fs::symlink_metadata(path).unwrap();
    all.insert(path.into(), (m.ino(), m.ctime(), m.ctime_nsec()));
    if m.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            files(&entry.unwrap().path(), all);
        }
    }
}

#[test]
fn foreign_journal_is_refused_before_touching_member_local_or_documents() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = configs(dir.path()).remove(0);
    cfg.peers.truncate(1);
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    for path in [&a, &b] {
        cfg.directory = path.join("raft");
        let store = Store::open_group(path, cfg.clone()).unwrap();
        insert(&store, 42).unwrap();
        store.group().unwrap().checkpoint().unwrap();
    }
    cfg.create = false;
    // Same bootstrap label, member, voter mapping, command and snapshot position.
    // The document store in A must refuse B's independently created journal.
    let mut before = BTreeMap::new();
    files(dir.path(), &mut before);
    let error = Store::open_group(&a, cfg.clone())
        .err()
        .expect("foreign journal");
    assert_eq!(error.code, 301, "{error}");
    assert!(
        error.to_string().contains("journal database ID mismatch"),
        "{error}"
    );
    let mut after = BTreeMap::new();
    files(dir.path(), &mut after);
    assert_eq!(before, after);
    cfg.directory = a.join("raft");
    let lease = fs::File::open(a.join("documents.mako/LOCK")).unwrap();
    lease.try_lock().unwrap();
    let busy = Store::open_group(&a, cfg.clone())
        .err()
        .expect("busy database");
    assert_eq!(busy.code, 24, "{busy}");
    let mut locked = BTreeMap::new();
    files(dir.path(), &mut locked);
    assert_eq!(before, locked);
    drop(lease);
    let reopened = Store::open_group(&a, cfg).unwrap();
    verify(&[Some(reopened)], 42);
}

#[test]
fn durable_fragment_requires_its_own_contiguous_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = Command::create_table(47, BOOTSTRAP, "documents".repeat(16))
        .unwrap()
        .encode()
        .unwrap();
    let frames = sto_rocksdb::replication_frames(bytes, 96).unwrap();
    assert!(frames.len() >= 3);
    for (skip, reason) in [
        (1, "missing replication prefix"),
        (2, "discontinuous replication prefix"),
    ] {
        let db = sto_rocksdb::Database::open(dir.path().join(skip.to_string()), 47, true).unwrap();
        let machine = Machine {
            db,
            generation: RwLock::new(()),
            redo_bytes: Default::default(),
        };
        let apply = |index, n: usize| {
            machine.apply_ordered(
                Position { index, term: 1 },
                OrderedEntry::local(Some(&frames[n])),
            )
        };
        if skip == 2 {
            apply(1, 0).unwrap();
        }
        let error = apply(skip, skip as usize).unwrap_err();
        assert!(
            matches!(error, HostError::Corruption(ref s) if s.contains(reason)),
            "{error}"
        );
    }
    assert!(matches!(
        application_error(Error::Storage("read".into())),
        HostError::Storage(_)
    ));
    assert!(matches!(
        application_error(Error::AppliedGap {
            expected: 1,
            received: 2
        }),
        HostError::Corruption(_)
    ));
}

#[test]
fn interrupted_document_journal_resumes_before_table_bootstrap() {
    use std::{fs, os::unix::process::ExitStatusExt, process::Command};
    const ROOT: &str = "MAKO_DOCUMENT_BOOTSTRAP_ROOT";
    const ADDRESS: &str = "MAKO_DOCUMENT_BOOTSTRAP_ADDRESS";
    let config = |path: &Path, address: String, create| Config {
        group: 47,
        node: 1,
        peers: vec![Peer {
            id: 1,
            address: address.clone(),
            endpoint: String::new(),
        }],
        listen: address,
        directory: path.join("raft"),
        create,
        ..Config::default()
    };
    if let Some(path) = std::env::var_os(ROOT) {
        let path = Path::new(&path);
        let cfg = config(
            path,
            std::env::var(ADDRESS).unwrap(),
            !path.join("documents.mako").exists(),
        );
        let _store = Store::open_group(path, cfg).unwrap();
        panic!("missed document bootstrap stop");
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let address = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .to_string();
    let marker = path.join("documents.mako/ADOPTING");
    let check_marker = || {
        // An unusable document intent must fail before opening member-local
        // for writing, even before publishing the selector.
        let saved = fs::read(&marker).unwrap();
        let mut altered = saved.clone();
        assert!(altered[16..].starts_with(b"mako.Hlc128BE.v1"));
        altered[16] ^= 1;
        fs::write(&marker, altered).unwrap();
        let mut before = BTreeMap::new();
        files(path, &mut before);
        let error = Store::open_group(path, config(path, address.clone(), false))
            .err()
            .expect("wrong row layout");
        assert_eq!(error.code, 301, "{error}");
        assert!(error.to_string().contains("adoption identity"), "{error}");
        let mut after = BTreeMap::new();
        files(path, &mut after);
        assert_eq!(before, after, "invalid document marker changed a database");
        fs::write(&marker, &saved).unwrap();
    };
    let mut allocated = None;
    for (key, point, signal) in [
        ("MAKO_RAFT_CRASH", "bootstrap.header", 9),
        ("RAFT_HOST_CRASH_POINT", "bootstrap.empty", 6),
    ] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "storage::backend::raft::tests::interrupted_document_journal_resumes_before_table_bootstrap", "--nocapture"])
            .env(ROOT, path).env(ADDRESS, &address).env(key, point).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.signal(), Some(signal), "{stderr}");
        assert!(stderr.contains(point), "{stderr}");
        assert!(marker.is_file());
        if point == "bootstrap.header" {
            let reservation = fs::read(path.join(".raft.allocating")).unwrap();
            let group = u64::from_be_bytes(reservation[..8].try_into().unwrap());
            assert_ne!(group, 0);
            assert_ne!(group, 47);
            allocated = Some(group);
            // Model a selector which survived before its link was published.
            fs::remove_file(path.join("documents")).unwrap();
            let selector = path.join("documents.mako/CURRENT");
            let contents = fs::read(&selector).unwrap();
            fs::remove_file(&selector).unwrap();
            check_marker();
            fs::write(selector, contents).unwrap();
        }
    }
    let saved = fs::read(&marker).unwrap();
    check_marker();
    let cfg = config(path, address, false);
    // The private store predates the document marker. Even an explicit
    // repeat of enrollment must not fabricate this voter's missing rows.
    let private = path.join("member-local");
    let retained = path.join("retained");
    fs::rename(&private, &retained).unwrap();
    let controller = sto_rocksdb::control_path(&private);
    let saved_controller = sto_rocksdb::control_path(&retained);
    fs::rename(&controller, &saved_controller).unwrap();
    for create in [true, false] {
        let error = Store::open_group(
            path,
            Config {
                create,
                ..cfg.clone()
            },
        )
        .err()
        .expect("missing voter-private store");
        assert_eq!(error.code, 2, "{error}");
        assert!(!private.exists());
        assert!(!controller.exists());
        assert_eq!(fs::read(&marker).unwrap(), saved);
    }
    fs::rename(saved_controller, controller).unwrap();
    fs::rename(retained, private).unwrap();
    let db = Store::open_group(path, cfg.clone()).unwrap();
    assert!(!marker.exists());
    assert!(!path.join(".raft.allocating").exists());
    assert_eq!(Some(db.group().unwrap().status().group), allocated);
    insert(&db, 1).unwrap();
    drop(db);
    fs::write(&marker, saved).unwrap();
    for create in [false, true] {
        let error = Store::open_group(
            path,
            Config {
                create,
                ..cfg.clone()
            },
        )
        .err()
        .expect("marker with documents");
        assert_eq!(error.code, 301);
        assert!(error.to_string().contains("bootstrap state"), "{error}");
    }
    assert!(marker.exists());
    fs::remove_file(marker).unwrap();
    fs::rename(path.join("documents"), path.join("hidden")).unwrap();
    let error = Store::open_group(path, cfg.clone())
        .err()
        .expect("missing document link");
    assert!(
        error
            .to_string()
            .contains("missing replica application database"),
        "{error}"
    );
    fs::rename(path.join("hidden"), path.join("documents")).unwrap();
    let restored = Store::open_group(path, cfg).unwrap();
    assert_eq!(Some(restored.group().unwrap().status().group), allocated);
    verify(&[Some(restored)], 1);
}

#[test]
fn live_install_rejects_an_existing_copy_from_another_history() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let open = |name: &str| Machine {
        db: sto_rocksdb::Database::open_with_layout(
            root.join(name),
            47,
            true,
            sto_rocksdb::BlockLayout::LargeValues,
        )
        .unwrap(),
        generation: RwLock::new(()),
        redo_bytes: Default::default(),
    };
    let at = Position { index: 1, term: 1 };
    let make = |name: &str| {
        let source = open(name);
        let command = Command::create_table(47, BOOTSTRAP, name.to_owned())
            .unwrap()
            .encode()
            .unwrap();
        source.apply(at, Some(&command)).unwrap();
        let path = root.join(format!("{name}-image"));
        source.create_checkpoint(&path, at).unwrap();
        let fingerprint = source.db.entry_fingerprint(at.index).unwrap();
        source.seal_checkpoint(&path, at, fingerprint).unwrap();
        (path, fingerprint)
    };
    let (a, old) = make("old");
    let (b, offered) = make("offered");
    assert_ne!(old, offered);
    let receiver = open("receiver");
    receiver.validate_origin(&b, at, [0; 32], offered).unwrap();
    assert!(receiver.validate_origin(&b, at, [0; 32], old).is_err());
    receiver.validate_checkpoint(&a, at).unwrap();
    receiver.validate_checkpoint(&a, at).unwrap();
    let error = receiver.validate_checkpoint(&b, at).unwrap_err();
    assert!(
        error.contains("staged checkpoint history mismatch"),
        "{error}"
    );
    assert_eq!(receiver.applied_position().unwrap(), Position::default());
    assert!(receiver.publish_checkpoint(&b, at).is_err());
    drop(receiver);
    let receiver = open("receiver");
    assert_eq!(receiver.applied_position().unwrap(), Position::default());
    receiver.restore_checkpoint(&a, at).unwrap();
    assert_eq!(receiver.db.entry_fingerprint(at.index).unwrap(), old);
}

#[test]
fn committed_commands_inconsistent_with_the_prefix_are_damage() {
    let dir = tempfile::tempdir().unwrap();
    let create = |name: &str| Command::create_table(47, BOOTSTRAP, name.into()).unwrap();
    let change = |table, request, generation| Command {
        group: 47,
        request,
        body: CommandBody::Transaction {
            commit_time: sto_rocksdb::CommitTime::new(
                sto_rocksdb::MakoTimestamp::new(0, 0, 1).unwrap(),
                Default::default(),
            ),
            mutations: vec![Mutation {
                table,
                key: vec![1],
                value: Some(vec![1]),
                generation,
                was_present: generation > 1,
            }],
            count_deltas: if generation == 1 {
                [(table, 1)].into()
            } else {
                Default::default()
            },
        },
    };
    let next = RequestId {
        client: 1,
        sequence: 3,
    };
    let mut errors = Vec::new();
    for (reason, last) in [
        ("RequestReuse", create("other")),
        ("UnknownTable", change(42, next, 1)),
        ("StaleCommitTime", change(1, next, 2)),
    ] {
        let db = sto_rocksdb::Database::open(dir.path().join(reason), 47, true).unwrap();
        let machine = Machine {
            db,
            generation: RwLock::new(()),
            redo_bytes: Default::default(),
        };
        let apply = |index, cmd: Command| {
            let bytes = cmd.encode().unwrap();
            assert_eq!(Command::decode(&bytes).unwrap(), cmd);
            machine.apply_ordered(
                Position { index, term: 1 },
                OrderedEntry::local(Some(&bytes)),
            )
        };
        apply(1, create(TABLE)).unwrap();
        apply(2, change(1, SEED, 1)).unwrap();
        let error = apply(3, last).unwrap_err();
        assert!(machine.db.is_fenced());
        let server = crate::error::Error::from(host_error(error));
        errors.push((reason, server.code, server.to_string()));
    }
    assert!(
        errors
            .iter()
            .all(|(reason, code, text)| *code == 301 && text.contains(reason)),
        "{errors:?}"
    );
    assert!(matches!(
        application_error(Error::Storage("read".into())),
        HostError::Storage(_)
    ));
    assert!(matches!(
        application_error(Error::Busy("occupied".into())),
        HostError::Busy(_)
    ));
}
