//! Process-death cuts on the same real application and local journal leases
//! as rebuild. An exit without reaching the named point is a test failure.
use super::*;
use std::os::unix::process::ExitStatusExt;
use sto_core::protocol::sessions::Kind;

fn committed(log: &Arc<Log<Mode>>, store: &Store, session: SessionKey) -> Transaction {
    let (tx, mut worker) = prepare_number(log, store, b"saved", Some(b"answer"), session, 1);
    log.apply(&Record::Decide {
        transaction: tx.clone(),
        outcome: Outcome::Commit,
    })
    .unwrap();
    complete(log, &tx);
    let mut participant = worker.resume_participant().unwrap();
    participant.install(tx.commit_time.timestamp()).unwrap();
    participant.finish(true).unwrap();
    tx
}

#[test]
fn stop_at_checkpoint() {
    let Some(root) = std::env::var_os("MAKO_TRUNCATION_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    let (log, store) = start(
        &root,
        false,
        std::env::var_os("MAKO_TRUNCATION_RAFT").is_some(),
    );
    let session = log.sessions().unwrap().open(Kind::Client).unwrap();
    let tx = committed(&log, &store, session);
    let position = log.status().unwrap().applied;
    fs::write(
        root.join("ready"),
        serde_json::to_vec(&(session, tx, position)).unwrap(),
    )
    .unwrap();
    log.set_checkpoint_bytes(1).unwrap();
    // The stop occurs on the host worker. Keep the database open until it
    // hits the selected point, including retirement of the previous image.
    loop {
        assert!(log.status().unwrap().failure.is_none());
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn crash_reopen(raft: bool, point: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let old = base(root, raft);
    let errors = root.join("child.log");
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "truncation::stop_at_checkpoint", "--nocapture"])
        .env("MAKO_TRUNCATION_ROOT", root)
        .stderr(fs::File::create(&errors).unwrap());
    let (signal, marker) = if point.starts_with("image.") {
        command.env("MAKO_RAFT_CRASH", point);
        (libc::SIGKILL, format!("crash {point}"))
    } else {
        command.env("RAFT_HOST_CRASH_POINT", point);
        (libc::SIGABRT, format!("crash point {point}"))
    };
    if raft {
        command.env("MAKO_TRUNCATION_RAFT", "1");
    }
    let mut child = command.spawn().unwrap();
    let start_time = Instant::now();
    let exit = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start_time.elapsed() > Duration::from_secs(40) {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "did not hit {point}: {}",
                fs::read_to_string(&errors).unwrap()
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let output = fs::read_to_string(&errors).unwrap();
    assert_eq!(exit.signal(), Some(signal), "{point}: {output}");
    assert!(output.contains(&marker), "{point}: {output}");
    let (session, tx, applied): (SessionKey, Transaction, raft_host::Position) =
        serde_json::from_slice(&fs::read(root.join("ready")).unwrap()).unwrap();
    let (log, store) = start(root, false, raft);
    assert_eq!(log.status().unwrap().log.checkpoint_bytes, 1, "{point}");
    wait_for_cut(&log, applied.index);
    assert_eq!(read(&log, b"key", 5), Some(b"base".to_vec()), "{point}");
    assert_eq!(read(&log, b"saved", 5), Some(b"answer".to_vec()), "{point}");
    let entry = log.lookup(tx.id).unwrap().unwrap();
    assert_eq!(entry.decision, Some(Outcome::Commit));
    complete(&log, &tx);
    assert_eq!(log.lookup(tx.id).unwrap(), Some(entry));
    let mut forged = tx.id;
    forged.token[0] ^= 1;
    assert_eq!(
        log.lookup(forged).unwrap_err().code,
        wire::ErrorCode::SessionExpired
    );
    let fresh = log.sessions().unwrap().open(Kind::Client).unwrap();
    assert!(fresh.id > session.id);
    log.sessions().unwrap().touch(session, 1).unwrap();
    assert_eq!(
        log.lookup(tx.id).unwrap().unwrap().decision,
        Some(Outcome::Commit)
    );
    let next = transaction_number(&log, session, 2);
    {
        let permit = log.admit().unwrap();
        let _pin = log
            .sessions()
            .unwrap()
            .reserve(next.id, 1, Kind::Client, permit.authority().unwrap())
            .unwrap();
        log.apply(&Record::Begin(next.clone())).unwrap();
    }
    log.apply(&Record::Decide {
        transaction: next.clone(),
        outcome: Outcome::Abort,
    })
    .unwrap();
    log.apply(&Record::Complete {
        transaction: next.clone(),
        outcome: Outcome::Abort,
    })
    .unwrap();
    assert_eq!(
        log.lookup(tx.id).unwrap_err().code,
        wire::ErrorCode::OldNumber
    );
    wait_for_cut(&log, log.status().unwrap().applied.index);
    log.shutdown();
    drop((store, log));
    for folder in ["images", "checkpoints"] {
        let files = fs::read_dir(root.join("log").join(folder))
            .unwrap()
            .collect::<std::io::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(files.len(), 1, "{point}: stale {folder}: {files:?}");
    }
    // At least two automatic cuts now separate this enrollment from
    // the data head. The old token must still reconstruct the latest state.
    if !raft && point == "checkpoint.trimmed" {
        remove_data(root);
        log::rebuild(&config(root), &old, &root.join("data")).unwrap();
    }
    let (log, _store) = start(root, false, raft);
    assert_eq!(
        log.lookup(tx.id).unwrap_err().code,
        wire::ErrorCode::OldNumber
    );
    assert_eq!(
        log.lookup(next.id).unwrap().unwrap().decision,
        Some(Outcome::Abort)
    );
    assert!(log.sessions().unwrap().open(Kind::Client).unwrap().id > fresh.id);
    assert_eq!(read(&log, b"saved", 5), Some(b"answer".to_vec()));
    log.shutdown();
}

fn wait_for_cut(log: &Log<Mode>, through: u64) {
    let started = Instant::now();
    loop {
        let status = log.status().unwrap();
        assert!(
            status.failure.is_none() && status.log.checkpoint_error.is_none(),
            "{status:?}"
        );
        if status.checkpoint.index >= through && !status.log.checkpointing {
            return;
        }
        assert!(started.elapsed() < Duration::from_secs(30), "{status:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

// Give every crash/recovery its own process budget. Include both the
// direct driver and a Raft group of one at every single stop point.
macro_rules! crash_test {
    ($name:ident, $point:literal) => {
        #[test]
        fn $name() {
            crash_reopen(false, $point);
            crash_reopen(true, $point);
        }
    };
}
crash_test!(before_freeze, "checkpoint.before-freeze");
crash_test!(frozen, "checkpoint.frozen");
crash_test!(sealed, "checkpoint.sealed");
crash_test!(validated, "checkpoint.validated");
crash_test!(manifest, "checkpoint.manifest");
crash_test!(synced, "checkpoint.synced");
crash_test!(reference_file, "image.synced");
crash_test!(reference_rename, "image.rename");
crash_test!(reference_directory, "image.dirsync");
crash_test!(reference, "checkpoint.reference");
crash_test!(trimmed, "checkpoint.trimmed");
crash_test!(authority, "snapshot.authority");
crash_test!(receipts, "checkpoint.receipts");
crash_test!(collected, "checkpoint.collected");
