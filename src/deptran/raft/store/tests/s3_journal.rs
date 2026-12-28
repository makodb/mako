#![cfg(feature = "s3-sim")]
//! Run under scripts/run_s3_sim.py. Faults are isolated to one Moto instance.
use mako_rocksdb_cloud::Simulator;
use raft_store::{
    journal::{encode_command, JournalPlacement, RocksLog, FORMAT},
    Hard, Identity, Record,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

const ID: Identity = Identity {
    site: 2,
    partition: 5,
    fingerprint: 8,
    format: 1,
};

struct Fixture {
    path: PathBuf,
    fault: PathBuf,
    tier: JournalPlacement,
}
impl Fixture {
    fn new(name: &str) -> Self {
        let port = std::env::var("MAKO_S3_SIM_PORT").expect("run scripts/run_s3_sim.py");
        let fault = PathBuf::from(std::env::var_os("MAKO_S3_SIM_FAULT").unwrap());
        let path = fault.parent().unwrap().join(name);
        let scope = Simulator::new(
            port.parse().unwrap(),
            "mako-sim",
            &format!("store-{name}/journal"),
        )
        .unwrap();
        Self {
            path,
            fault,
            tier: JournalPlacement::Simulation(scope),
        }
    }
    fn open(&self, create: bool) -> Result<RocksLog, String> {
        RocksLog::open_with_placement(&self.path, ID, b"raft", create, true, &self.tier)
    }
    fn inject(&self, kind: &str) {
        fs::write(&self.fault, kind).unwrap();
    }
    fn clear(&self) {
        fs::remove_file(&self.fault).unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.fault);
    }
}

fn record(index: u64, commit: u64) -> Record<Vec<u8>> {
    Record {
        hard: Some(Hard {
            term: 3,
            vote: 2,
            commit,
        }),
        replace_from: Some(index),
        entries: vec![(3, encode_command(Some(&index.to_be_bytes())))],
        ..Record::default()
    }
}

fn native_id(path: &Path) -> Vec<u8> {
    fs::read(path.join("base/IDENTITY")).unwrap()
}

#[test]
fn first_opt_in_checks_authority_and_service_before_binding() {
    let t = Fixture::new("cutover");
    let mut src = RocksLog::open(&t.path, ID, b"raft", true, true).unwrap();
    src.journal.persist(record(1, 1)).unwrap();
    src.journal.flush().unwrap();
    let id = native_id(&t.path);
    assert!(
        t.open(false).is_err(),
        "another process still holds the lock"
    );
    drop(src);
    assert!(RocksLog::open_with_placement(&t.path, ID, b"other", false, true, &t.tier).is_err());
    assert!(RocksLog::open_with_placement(&t.path, ID, b"raft", false, false, &t.tier).is_err());
    assert!(RocksLog::open_with_placement(
        &t.path,
        ID,
        b"raft",
        false,
        true,
        &t.tier.existing_only()
    )
    .is_err());
    fs::remove_file(t.path.join("base/IDENTITY")).unwrap();
    assert!(t.open(false).is_err());
    assert!(!t.path.join("base/IDENTITY").exists());
    fs::write(t.path.join("base/IDENTITY"), &id).unwrap();
    t.inject("journal-probe");
    assert!(t.open(false).is_err());
    t.clear();
    assert!(!t.path.join("JOURNAL-S3").exists());
    assert_eq!(fs::read(t.path.join("FORMAT")).unwrap(), FORMAT);
    let original = RocksLog::open(&t.path, ID, b"raft", false, true).unwrap();
    assert_eq!(original.journal.state.hard.commit, 1);
    drop(original);
    let mut log = t.open(false).unwrap();
    assert_eq!(native_id(&t.path), id);
    log.journal.persist(record(2, 1)).unwrap();
    log.journal.flush().unwrap();
    drop(log);
    assert!(RocksLog::open(&t.path, ID, b"raft", false, true).is_err());
    let live = t.path.join("JOURNAL-S3");
    let mut marker = fs::read(&live).unwrap();
    fs::remove_file(&live).unwrap();
    assert!(t.open(false).is_err());
    let nonce = marker.iter().position(|b| *b == b'\n').unwrap() - 1;
    marker[nonce] = if marker[nonce] == b'1' { b'2' } else { b'1' };
    fs::write(&live, marker).unwrap();
    assert!(t.open(false).is_err());
}

#[test]
fn interrupted_format_switch_requires_the_original_scope_and_resumes() {
    let t = Fixture::new("interrupted");
    let mut local = RocksLog::open(&t.path, ID, b"raft", true, true).unwrap();
    local.journal.persist(record(1, 1)).unwrap();
    local.journal.flush().unwrap();
    drop(local);
    // Simulate a crash after JOURNAL-S3 is durable but before FORMAT
    // changes. No table has been written through the tiered filesystem.
    drop(t.open(false).unwrap());
    fs::write(t.path.join("FORMAT"), FORMAT).unwrap();
    assert!(RocksLog::open(&t.path, ID, b"raft", false, true).is_err());
    let other = Fixture::new("wrong-scope");
    assert!(RocksLog::open_with_placement(&t.path, ID, b"raft", false, true, &other.tier).is_err());
    assert_eq!(fs::read(t.path.join("FORMAT")).unwrap(), FORMAT);
    let mut resumed = t.open(false).unwrap();
    assert_eq!(resumed.journal.state.hard.commit, 1);
    resumed.journal.persist(record(2, 2)).unwrap();
    resumed.journal.flush().unwrap();
    drop(resumed);
    assert_eq!(t.open(false).unwrap().journal.state.hard.commit, 2);
}

#[test]
fn missing_sst_and_lost_put_preserve_commit_vote_and_uncommitted_suffix() {
    let t = Fixture::new("outage");
    let mut log = t.open(true).unwrap();
    log.journal.persist(record(1, 1)).unwrap();
    log.journal.flush().unwrap();
    log.journal.persist(record(2, 1)).unwrap();
    let sequence = log.journal.sequence;
    t.inject("journal-lost");
    assert!(log.journal.flush().is_err());
    assert!(log.journal.persist(record(3, 3)).is_err());
    drop(log);
    t.inject("journal-missing");
    assert!(t.open(false).is_err());
    t.clear();
    let mut restored = t.open(false).unwrap();
    assert_eq!(restored.journal.sequence, sequence);
    let state = &restored.journal.state;
    assert_eq!(
        (state.hard.term, state.hard.vote, state.hard.commit),
        (3, 2, 1)
    );
    assert_eq!(state.entries.len(), 2);
    assert_eq!(
        state.entries[1].1,
        encode_command(Some(&2u64.to_be_bytes()))
    );
    // Flush the uncommitted suffix to a remote table. A later leader
    // replaces it without overwriting an object or changing entry 1.
    restored.journal.flush().unwrap();
    let committed = restored.journal.state.entries[0].clone();
    let replacement = (4, encode_command(Some(b"replacement")));
    let next = (4, encode_command(Some(b"next")));
    restored
        .journal
        .persist(Record {
            hard: Some(Hard {
                term: 4,
                vote: 1,
                commit: 3,
            }),
            replace_from: Some(2),
            entries: vec![replacement.clone(), next.clone()],
            ..Record::default()
        })
        .unwrap();
    restored.journal.flush().unwrap();
    drop(restored);
    let final_log = t.open(false).unwrap();
    let state = &final_log.journal.state;
    assert_eq!(
        (state.hard.term, state.hard.vote, state.hard.commit),
        (4, 1, 3)
    );
    assert_eq!(state.entries, vec![committed, replacement, next]);
}
