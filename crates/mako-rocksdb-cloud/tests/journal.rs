#![cfg(feature = "s3-sim")]

use mako_rocksdb_cloud::{checkpoint, Simulator};
use rocksdb::{DBRecoveryMode, Options, WriteOptions, DB};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn options() -> Options {
    let mut o = Options::default();
    o.set_use_fsync(true);
    o.set_paranoid_checks(true);
    o.set_track_and_verify_wals_in_manifest(true);
    o.set_wal_recovery_mode(DBRecoveryMode::AbsoluteConsistency);
    o.set_disable_auto_compactions(true);
    o
}

fn port() -> u16 {
    std::env::var("MAKO_S3_SIM_PORT")
        .expect("use an isolated loopback Moto server with a mako-sim bucket")
        .parse()
        .unwrap()
}

fn scope(test: &str) -> Simulator {
    Simulator::new(
        port(),
        "mako-sim",
        &format!("journal-{test}-{}", std::process::id()),
    )
    .unwrap()
}

fn files(dir: &Path, extension: &str) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|ext| ext == extension))
        .collect()
}

fn reference(path: &Path) -> Vec<u8> {
    let bytes = fs::read(path).unwrap();
    assert_eq!(bytes.len(), 52);
    assert!(bytes.starts_with(b"MS3REF01"));
    assert!(u64::from_le_bytes(bytes[8..16].try_into().unwrap()) > 52);
    bytes
}

#[test]
fn kill_after_synchronous_wal_write() {
    const CHILD: &str = "MAKO_S3_JOURNAL_CHILD";
    if let Some(root) = std::env::var_os(CHILD) {
        let root = PathBuf::from(root);
        let s3: Simulator = std::env::var("MAKO_S3_JOURNAL_TEST_SCOPE")
            .unwrap()
            .parse()
            .unwrap();
        let db = s3.open_journal(&root.join("db"), options(), true).unwrap();
        let mut w = WriteOptions::default();
        w.set_sync(true);
        db.put_opt(b"flushed", vec![7u8; 131072], &w).unwrap();
        db.flush().unwrap();
        db.put_opt(b"tail", b"local WAL", &w).unwrap();
        fs::write(root.join("ready"), b"ok").unwrap();
        loop {
            std::thread::park()
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("db");
    let s3 = scope("crash");
    let spec = s3.identity();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["kill_after_synchronous_wal_write", "--exact", "--nocapture"])
        .env(CHILD, tmp.path())
        .env(
            "MAKO_S3_JOURNAL_TEST_SCOPE",
            spec.strip_prefix("http://127.0.0.1:").unwrap(),
        )
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    while !tmp.path().join("ready").exists() {
        assert!(child.try_wait().unwrap().is_none(), "journal child failed");
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            panic!("journal child timeout");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    assert!(path.join("IDENTITY").is_file());
    let current = fs::read_to_string(path.join("CURRENT")).unwrap();
    assert!(current.starts_with("MANIFEST-") && path.join(current.trim()).is_file());
    assert!(!path.join("CLOUDMANIFEST").exists());
    assert!(files(&path, "log")
        .iter()
        .any(|f| f.metadata().unwrap().len() > 0));
    let tables = files(&path, "sst");
    assert_eq!(tables.len(), 1);
    reference(&tables[0]);
    let db = s3.open_journal(&path, options(), false).unwrap();
    assert_eq!(db.get(b"flushed").unwrap().unwrap(), vec![7u8; 131072]);
    assert_eq!(db.get(b"tail").unwrap().unwrap(), b"local WAL");
    drop(db);
    fs::remove_file(path.join("CURRENT")).unwrap();
    assert!(s3.open_journal(&path, options(), false).is_err());
    assert!(!path.join("CURRENT").exists());
}

#[test]
fn local_tables_remain_readable_until_compaction() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("db");
    let mut o = options();
    o.create_if_missing(true);
    let local = DB::open(&o, &path).unwrap();
    local.put(b"preserve", b"yes").unwrap();
    local.put(b"key", b"initial").unwrap();
    local.flush().unwrap();
    drop(local);
    let old = files(&path, "sst").pop().unwrap();
    let contents = fs::read(&old).unwrap();
    let s3 = scope("mixed");
    s3.probe_journal().unwrap();
    let missing = Simulator::new(port(), "absent-sim-bucket", "scope").unwrap();
    assert!(missing.probe_journal().is_err());
    let db = s3.open_journal(&path, options(), false).unwrap();
    assert_eq!(db.get(b"key").unwrap().unwrap(), b"initial");
    let snapshot = db.snapshot();
    for v in [b"1", b"2", b"3"] {
        db.put(b"key", v).unwrap();
        db.put(b"second", v).unwrap();
        db.flush().unwrap();
    }
    assert_eq!(fs::read(&old).unwrap(), contents);
    assert_eq!(snapshot.get(b"key").unwrap().unwrap(), b"initial");
    drop(snapshot);
    db.compact_range::<&[u8], &[u8]>(None, None);
    let live = db.live_files().unwrap();
    assert_eq!(live.len(), 1);
    let table = path.join(live[0].name.trim_start_matches('/'));
    let bytes = reference(&table);
    assert_eq!(
        u64::from_le_bytes(bytes[8..16].try_into().unwrap()),
        live[0].size as u64
    );
    let copy = tmp.path().join("checkpoint");
    checkpoint(&db, &copy).unwrap();
    drop(db);
    let plain = DB::open_for_read_only(&options(), &copy, false).unwrap();
    let reopened = s3.open_journal(&path, options(), false).unwrap();
    for reader in [plain, reopened] {
        assert_eq!(reader.get(b"key").unwrap().unwrap(), b"3");
        assert_eq!(reader.get(b"preserve").unwrap().unwrap(), b"yes");
    }
}

#[test]
fn stale_reference_and_replaced_object_are_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("db");
    let s3 = scope("wrong-object");
    {
        let db = s3.open_journal(&dir, options(), true).unwrap();
        db.put(b"k", b"v").unwrap();
        db.flush().unwrap();
    }
    let table = files(&dir, "sst").pop().unwrap();
    let bytes = reference(&table);
    assert!(scope("wrong-prefix")
        .open_journal(&dir, options(), false)
        .is_err());
    let mut changed = bytes.clone();
    changed[16] ^= 1;
    fs::write(&table, changed).unwrap();
    assert!(s3.open_journal(&dir, options(), false).is_err());
    fs::write(&table, bytes).unwrap();
    let db = s3.open_journal(&dir, options(), false).unwrap();
    assert_eq!(db.get(b"k").unwrap().unwrap(), b"v");
    drop(db);
    // Replace the private fixture with a different object of identical length.
    // The simulator is provisioned by the same Python environment as this test.
    let result = Command::new("python3")
        .args([
            "-c",
            r#"
import boto3, sys
from botocore.config import Config
port, prefix = int(sys.argv[1]), sys.argv[2]
s3 = boto3.client("s3", endpoint_url=f"http://127.0.0.1:{port}",
                  region_name="us-east-1", aws_access_key_id="simulation",
                  aws_secret_access_key="simulation",
                  config=Config(proxies={}, ignore_configured_endpoint_urls=True))
items = s3.list_objects_v2(Bucket="mako-sim", Prefix=prefix + "/")["Contents"]
assert len(items) == 1 and ".sst-" in items[0]["Key"], items
item = items[0]
s3.put_object(Bucket="mako-sim", Key=item["Key"], Body=bytes(item["Size"]))
"#,
            &port().to_string(),
            &format!("journal-wrong-object-{}", std::process::id()),
        ])
        .status()
        .unwrap();
    assert!(result.success());
    let e = s3
        .open_journal(&dir, options(), false)
        .expect_err("wrong SST must fail");
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidData, "{e}");
    let e = e.to_string();
    assert!(
        e.contains("journal SST") || e.contains("Journal SST"),
        "{e}"
    );
}

#[test]
fn reusing_an_unpublished_file_number_does_not_replace_its_object() {
    let tmp = tempfile::tempdir().unwrap();
    let s3 = scope("reuse");
    let first = tmp.path().join("before");
    let retry = tmp.path().join("retry");
    drop(s3.open_journal(&first, options(), true).unwrap());
    // Two attempts from the identical closed local manifest model a crash
    // after PUT but before the new version was committed to that manifest.
    fs::create_dir(&retry).unwrap();
    for entry in fs::read_dir(&first).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            fs::copy(entry.path(), retry.join(entry.file_name())).unwrap();
        }
    }
    let flush = |dir: &Path, value: &[u8]| {
        let db = s3.open_journal(dir, options(), false).unwrap();
        db.put(b"attempt", value).unwrap();
        db.flush().unwrap();
        files(dir, "sst").pop().unwrap()
    };
    let old = flush(&first, b"old");
    let new = flush(&retry, b"new");
    assert_eq!(old.file_name(), new.file_name());
    assert_ne!(reference(&old)[16..32], reference(&new)[16..32]);
    for (dir, value) in [(&first, b"old"), (&retry, b"new")] {
        let db = s3.open_journal(dir, options(), false).unwrap();
        assert_eq!(db.get(b"attempt").unwrap().unwrap(), value);
    }
}

#[test]
fn failed_sst_upload_leaves_the_synced_wal_recoverable() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    // Let the bucket check succeed, then drop the listener before any PUT.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let s3 = Simulator::new(listener.local_addr().unwrap().port(), "mako-sim", "offline").unwrap();
    let check = std::thread::spawn(move || {
        let (mut connection, _) = listener.accept().unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = BufReader::new(&mut connection).lines();
        assert!(request
            .next()
            .unwrap()
            .unwrap()
            .starts_with("HEAD /mako-sim"));
        while !request.next().unwrap().unwrap().is_empty() {}
        connection
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .unwrap();
    });
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("db");
    let db = s3.open_journal(&path, options(), true).unwrap();
    check.join().unwrap();
    let mut w = WriteOptions::default();
    w.set_sync(true);
    db.put_opt(b"key", b"synced", &w).unwrap();
    assert!(db.flush().is_err(), "missing endpoint must fail the flush");
    drop(db);
    assert!(files(&path, "log")
        .iter()
        .any(|f| f.metadata().unwrap().len() > 0));
    // No remote SST was published. Inspect the recovered local bytes using
    // ordinary RocksDB so no network call can help the recovery.
    let recovered = DB::open(&options(), &path).unwrap();
    assert_eq!(recovered.get(b"key").unwrap().unwrap(), b"synced");
}
