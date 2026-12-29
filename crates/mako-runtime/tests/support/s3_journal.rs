//! Journal SSTs can move independently of the working image. The local WAL
//! owns the suffix after the last flush, including across a process kill.
use super::{config, exercise, node, restart, s3_recovery, scope, Config, EngineConfig, Process};
use std::{fs, path::Path, process::Command};

const TAIL: &[u8] = b"acknowledged-after-journal-flush";

fn journal_files(base: &Path, extension: &str) -> Vec<Vec<u8>> {
    fs::read_dir(base)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == extension))
        .map(|path| fs::read(path).unwrap())
        .collect()
}

fn assert_marker(root: &Path, expected: &str) -> String {
    let marker = fs::read_to_string(root.join("log/JOURNAL-S3")).unwrap();
    let mut lines = marker.lines();
    let id = lines
        .next()
        .unwrap()
        .strip_prefix(expected)
        .unwrap()
        .strip_prefix("/journal/j-")
        .unwrap();
    assert_eq!(id.len(), 32);
    assert!(id.bytes().all(|c| c.is_ascii_hexdigit()));
    let base = root.join("log/base");
    let native_id = fs::read_to_string(base.join("IDENTITY")).unwrap();
    assert_eq!(lines.next(), Some(native_id.trim()));
    let current = fs::read_to_string(base.join("CURRENT")).unwrap();
    assert!(current.starts_with("MANIFEST-"));
    assert!(base.join(current.trim()).is_file());
    assert!(journal_files(&base, "sst")
        .iter()
        .any(|file| file.len() == 52 && file.starts_with(b"MS3REF01")));
    marker
}

fn cycle(raft: bool, masstree: bool, cloud_working: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut cfg = config(root, raft);
    let data = root.join("data");
    cfg.engine = EngineConfig::RocksDb {
        history: Default::default(),
        directory: data.clone(),
        masstree,
    };
    let (sim, spec) = scope();
    let journal_spec = format!("{spec}/logs");
    let journal_flags = ["--journal-s3-sim", &journal_spec];
    let mut flags = journal_flags.to_vec();
    if cloud_working {
        flags.extend(["--s3-sim", &spec]);
    } else {
        // Start from a stopped, ordinary local deployment. Opting in must
        // preserve the native DB identity and previously committed state.
        let mut local = Process::start(cfg.clone());
        exercise(&local, None, b"local", true);
        local.stop();
        restart(&mut cfg, &data, masstree);
        assert!(!root.join("log/JOURNAL-S3").exists());
    }
    let expected = node::simulation_scope(&cfg, sim.child("logs").unwrap())
        .unwrap()
        .identity();
    let base = root.join("log/base");
    let native = fs::read(base.join("IDENTITY")).ok();
    let start = |cfg: &Config, args: &[&str]| {
        let p = Process::spawn_with_args(cfg.clone(), &[], args);
        p.wait_ready();
        p
    };
    let mut child = start(&cfg, &flags);
    exercise(
        &child,
        (!cloud_working).then_some(b"local".as_slice()),
        b"checkpoint",
        true,
    );
    child.stop();
    if !cloud_working {
        assert_eq!(native.unwrap(), fs::read(base.join("IDENTITY")).unwrap());
    }
    let marker = assert_marker(root, &expected);
    let selected = fs::read_to_string(sto_rocksdb::control_path(&data).join("CURRENT")).unwrap();
    assert_eq!(selected.starts_with("s3-"), cloud_working);
    restart(&mut cfg, &data, masstree);
    let identity = root.join("identity.json");
    s3_recovery::run(&cfg, &flags, &identity, None);

    let mut child = start(&cfg, &flags);
    exercise(&child, Some(b"checkpoint"), TAIL, false);
    child.crash();
    assert!(
        journal_files(&base, "log")
            .iter()
            .any(|wal| { wal.windows(TAIL.len()).any(|bytes| bytes == TAIL) }),
        "acknowledged tail missing from local journal WAL"
    );
    assert_eq!(marker, assert_marker(root, &expected));

    // A killed cloud writer is fenced. Reconstruct into a fresh generation
    // using only this journal and the enrolled checkpoint. A local working
    // image can instead reopen in place after the same kill.
    if cloud_working {
        let fresh = root.join("reconstructed");
        s3_recovery::run(&cfg, &flags, &identity, Some(&fresh));
        restart(&mut cfg, &fresh, masstree);
    }
    let mut child = start(&cfg, &flags);
    exercise(&child, Some(TAIL), b"confirmed", false);
    child.stop();

    let rollback = root.join("rollback");
    s3_recovery::run(&cfg, &journal_flags, &identity, Some(&rollback));
    restart(&mut cfg, &rollback, false);
    let mut child = start(&cfg, &journal_flags);
    exercise(&child, Some(b"confirmed"), b"local-again", true);
    child.stop();
    assert_eq!(marker, assert_marker(root, &expected));
}

#[test]
fn local_journal_opt_in_and_wal_recovery() {
    cycle(false, false, false);
}
#[test]
fn raft_journal_opt_in_and_wal_recovery() {
    cycle(true, false, false);
}
#[test]
fn local_journal_and_cloud_working_rebuild() {
    cycle(false, false, true);
}
#[test]
fn raft_journal_and_cloud_working_rebuild() {
    cycle(true, false, true);
}
#[cfg(feature = "masstree-engine")]
#[test]
fn masstree_local_journal_wal_recovery() {
    cycle(false, true, false);
}
#[cfg(feature = "masstree-engine")]
#[test]
fn masstree_raft_journal_wal_recovery() {
    cycle(true, true, false);
}
#[cfg(feature = "masstree-engine")]
#[test]
fn masstree_local_journal_and_cloud_working_rebuild() {
    cycle(false, true, true);
}
#[cfg(feature = "masstree-engine")]
#[test]
fn masstree_raft_journal_and_cloud_working_rebuild() {
    cycle(true, true, true);
}

#[test]
fn offline_commands_cannot_opt_in_a_local_journal() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut cfg = config(root, false);
    let mut child = Process::start(cfg.clone());
    exercise(&child, None, b"checkpoint", true);
    child.stop();
    restart(&mut cfg, &root.join("data"), false);

    let (_, spec) = scope();
    let flags = ["--journal-s3-sim", &spec];
    let identity = root.join("identity.json");
    let destination = root.join("recovered");
    let format = root.join("log/FORMAT");
    let original = fs::read(&format).unwrap();
    let failed = s3_recovery::invoke(&cfg, &flags, &identity, None);
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    assert!(!identity.exists());
    s3_recovery::run(&cfg, &[], &identity, None);
    let failed = s3_recovery::invoke(&cfg, &flags, &identity, Some(&destination));
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    assert!(!destination.exists());
    assert_eq!(fs::read(&format).unwrap(), original);
    assert!(!root.join("log/JOURNAL-S3").exists());
}

fn rejected(cfg: &Config, args: &[&str]) {
    let config = tempfile::Builder::new().suffix(".json").tempfile().unwrap();
    serde_json::to_writer(config.as_file(), cfg).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mako_node"))
        .arg("--config")
        .arg(config.path())
        .arg("--exit-on-stdin-close")
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.code().is_some_and(|code| code != 0),
        "{output:?}"
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("MAKO_READY"));
}

#[test]
fn journal_rejects_weak_sync_and_missing_or_different_scope() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut cfg = config(root, false);
    let (_, spec) = scope();
    let flags = ["--journal-s3-sim", &spec];
    cfg.persistence.as_mut().unwrap().sync_writes = false;
    rejected(&cfg, &flags);
    assert!(!root.join("log").exists());
    cfg.persistence.as_mut().unwrap().sync_writes = true;
    let mut child = Process::spawn_with_args(cfg.clone(), &[], &flags);
    child.wait_ready();
    exercise(&child, None, b"saved", true);
    child.stop();
    restart(&mut cfg, &root.join("data"), false);
    let marker = root.join("log/JOURNAL-S3");
    let saved = fs::read(&marker).unwrap();
    rejected(&cfg, &[]);
    rejected(&cfg, &["--journal-s3-sim", &format!("{spec}/other")]);
    assert_eq!(saved, fs::read(&marker).unwrap());
    let mut child = Process::spawn_with_args(cfg, &[], &flags);
    child.wait_ready();
    exercise(&child, Some(b"saved"), b"verified", false);
    child.stop();
}

#[test]
fn foreign_log_does_not_dirty_a_cloud_image_or_enable_journal_tiering() {
    use mako_runtime::{node::RunningNode, wire::ErrorCode};
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::MetadataExt;

    fn inventory(path: &Path, hash: &mut Sha256) {
        let m = fs::symlink_metadata(path).unwrap();
        hash.update(path.as_os_str().as_encoded_bytes());
        for n in [m.ino(), m.len(), m.ctime() as u64, m.ctime_nsec() as u64] {
            hash.update(n.to_be_bytes());
        }
        if m.is_dir() {
            let mut paths: Vec<_> = fs::read_dir(path)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            paths.sort();
            for path in paths {
                inventory(&path, hash);
            }
        } else if m.is_symlink() {
            hash.update(fs::read_link(path).unwrap().as_os_str().as_encoded_bytes());
        } else {
            hash.update(fs::read(path).unwrap());
        }
    }

    let (base, _) = scope();
    for tiered in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        let sim = base
            .child(if tiered { "bound" } else { "cutover" })
            .unwrap();
        for root in [&a, &b] {
            fs::create_dir(root).unwrap();
            drop(
                RunningNode::start_simulated(
                    config(root, false),
                    Some(sim.clone()),
                    tiered.then(|| sim.clone()),
                )
                .unwrap(),
            );
        }
        fs::rename(a.join("log"), a.join("saved")).unwrap();
        fs::rename(b.join("log"), a.join("log")).unwrap();
        assert_eq!(a.join("log/JOURNAL-S3").exists(), tiered);
        let mut cfg = config(&a, false);
        restart(&mut cfg, &a.join("data"), false);
        let open =
            || RunningNode::start_simulated(cfg.clone(), Some(sim.clone()), Some(sim.clone()));
        let files = || {
            let mut hash = Sha256::new();
            inventory(tmp.path(), &mut hash);
            hash.finalize()
        };
        let before = files();
        // The loopback fixture also records attempted writes to remote
        // objects, including any journal cutover probe or manifest roll.
        let guard = std::env::var_os("MAKO_S3_SIM_FAULT");
        if let Some(path) = &guard {
            fs::write(path, "journal-inspection").unwrap();
        }
        let result = open();
        if let Some(path) = guard {
            fs::remove_file(path).unwrap();
        }
        let error = result.err().expect("substituted cloud journal accepted");
        assert_eq!(error.code, ErrorCode::Corruption, "{error}");
        assert!(
            error.message.contains("journal database ID mismatch"),
            "{error}"
        );
        assert_eq!(files(), before);
        fs::rename(a.join("log"), b.join("log")).unwrap();
        fs::rename(a.join("saved"), a.join("log")).unwrap();
        drop(open().unwrap());
        assert!(a.join("log/JOURNAL-S3").exists());
    }
}
