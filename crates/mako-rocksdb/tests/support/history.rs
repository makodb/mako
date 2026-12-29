//! Exercise actual ordered history advances. The parent owns and reaps
//! the child, including on timeout, without running any native exit hooks.
use mako_rocksdb::{HistoryStatus, DB};
use std::time::{Duration, Instant};

pub fn wait(db: &DB, ready: impl Fn(HistoryStatus) -> bool) -> HistoryStatus {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = db.history_status().unwrap();
        if ready(status) {
            return status;
        }
        assert!(Instant::now() < deadline, "history stalled: {status:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(feature = "native-fixtures")]
pub fn kill_at_advances(
    accelerated: bool,
    exercise: impl Fn(&std::path::Path),
    reopen: impl Fn(&std::path::Path),
) {
    use std::{fs, os::unix::process::ExitStatusExt, process::Command};
    const ROOT: &str = "MAKO_HISTORY_TEST_ROOT";
    if let Some(path) = std::env::var_os(ROOT) {
        exercise(std::path::Path::new(&path));
        std::thread::sleep(Duration::from_secs(60));
        panic!("parent failed to kill child");
    }
    let root = super::Directory::new();
    for step in ["ordered", "materialized", "recorded", "refreshed"]
        .into_iter()
        .chain(accelerated.then_some("collected"))
    {
        let dir = root.0.join(step);
        fs::create_dir_all(&dir).unwrap();
        let ready = dir.join("ready");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .env(ROOT, &dir)
            .env("MAKO_HISTORY_CRASH_STEP", step)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(45);
        while !ready.is_file() && Instant::now() < deadline {
            assert!(
                child.try_wait().unwrap().is_none(),
                "writer exited before {step}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        child.kill().unwrap();
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
        assert_eq!(fs::read_to_string(&ready).unwrap(), step);
        reopen(&dir);
    }
}

#[cfg(feature = "native-fixtures")]
/// Compare the logical version sets even when one replica has already
/// compacted. With iter_start_ts RocksDB returns internal keys, including
/// the 16-byte timestamp (possibly collapsed) and 8-byte sequence/type.
pub fn retained(
    db: &rocksdb::DBWithThreadMode<rocksdb::SingleThreaded>,
    family: &str,
    cutoff: mako_rocksdb::MakoTimestamp,
) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut options = super::layout::latest();
    options.set_iter_start_ts([0; 16]);
    let mut iter = db.raw_iterator_cf_opt(db.cf_handle(family).unwrap(), options);
    iter.seek_to_first();
    let mut kept = Vec::new();
    let mut anchor = None;
    while iter.valid() {
        let internal = iter.key().unwrap();
        let key = &internal[..internal.len() - 24];
        let data = iter.value().unwrap();
        let time =
            mako_rocksdb::MakoTimestamp::from_be_bytes(data[..16].try_into().unwrap()).unwrap();
        if time > cutoff {
            kept.push((key.to_vec(), data.to_vec()));
        } else if anchor.as_deref() != Some(key) {
            anchor = Some(key.to_vec());
            if data[28] == 1 {
                kept.push((key.to_vec(), data.to_vec()));
            } else {
                assert_eq!(data[28], 0);
            }
        }
        iter.next();
    }
    iter.status().unwrap();
    kept
}
