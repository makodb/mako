use super::*;
use sto_core::limits::MAX_VALUE;

// Exercise arbitrary binary values, including data that compression cannot
// turn into a tiny disk write. Fixed seed keeps fixtures reproducible.
fn binary_value(size: usize) -> Vec<u8> {
    let mut bytes = vec![0; size];
    let mut state = 0x73ac_091d_35b8_e26fu64;
    for chunk in bytes.chunks_mut(8) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        chunk.copy_from_slice(&state.to_le_bytes()[..chunk.len()]);
    }
    bytes
}

fn adopted_values(masstree: bool) {
    let root = Directory::new();
    native_fixture(&root.0);
    let maximum = binary_value(MAX_VALUE);
    {
        let raw = rocksdb::DB::open_cf(&rocksdb::Options::default(), &root.0, ["default", "other"])
            .unwrap();
        raw.put(b"large", &maximum).unwrap();
    }
    {
        let db = open(&root.0, masstree);
        assert_eq!(db.get(b"large").unwrap().unwrap(), maximum);
        for size in [65_535, 65_536, 1024 * 1024, MAX_VALUE] {
            let value = vec![0x31; size];
            let tx = db.transaction();
            tx.put(b"written", &value).unwrap();
            assert_eq!(tx.get(b"written").unwrap().unwrap(), value);
            tx.commit().unwrap();
            assert_eq!(db.get(b"written").unwrap().unwrap(), value);
        }
        // Oversized values and aggregate staged bytes must abort the whole
        // transaction, leaving the first write and every other row unchanged.
        let tx = db.transaction();
        tx.put(b"written", b"must abort").unwrap();
        tx.put(b"bad", vec![1; MAX_VALUE + 1]).unwrap_err();
        assert!(tx.commit().is_err());
        assert_eq!(db.get(b"written").unwrap().unwrap(), vec![0x31; MAX_VALUE]);
        let tx = db.transaction();
        tx.put(b"one", &maximum).unwrap();
        assert!(tx.put(b"two", &maximum).is_err());
        assert!(tx.commit().is_err());
        assert_eq!(db.get(b"one").unwrap(), None);
        assert_eq!(db.get(b"two").unwrap(), None);
        // A maximum row plus a second large row fits the aggregate contract.
        let tx = db.transaction();
        tx.put(b"one", &maximum).unwrap();
        tx.put(b"two", vec![7; MAX_VALUE - 4096]).unwrap();
        tx.commit().unwrap();
        db.delete(b"large").unwrap();
        db.delete(b"written").unwrap();
        let rows = db
            .iterator(IteratorMode::Start)
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(rows
            .iter()
            .any(|(k, v)| k.as_ref() == b"one" && v.as_ref() == maximum));
        let reverse = db
            .iterator(IteratorMode::End)
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(reverse, rows.into_iter().rev().collect::<Vec<_>>());
    }
    // Reopen through the other mode and then inspect exact native row bytes.
    {
        let db = open(&root.0, false);
        assert_eq!(db.get(b"one").unwrap().unwrap(), maximum);
        assert_eq!(db.get(b"two").unwrap().unwrap(), vec![7; MAX_VALUE - 4096]);
    }
    let raw = rocksdb::DB::open_cf(
        &rocksdb::Options::default(),
        &root.0,
        rocksdb::DB::list_cf(&rocksdb::Options::default(), &root.0).unwrap(),
    )
    .unwrap();
    assert_eq!(raw.get(b"one").unwrap().unwrap(), maximum);
    assert_eq!(raw.get(b"two").unwrap().unwrap(), vec![7; MAX_VALUE - 4096]);
}

#[test]
fn direct_adoption_boundaries_atomicity_and_native_reopen() {
    adopted_values(false);
}
#[test]
#[cfg(feature = "masstree-engine")]
fn masstree_adoption_boundaries_checkpoint_and_engine_switch() {
    adopted_values(true);
}
#[test]
fn local_log_large_value_survives_process_kill() {
    crash_payload(false, false, true);
}
#[test]
fn raft_log_large_value_survives_process_kill() {
    crash_payload(false, true, true);
}
#[test]
#[cfg(feature = "masstree-engine")]
fn masstree_large_value_survives_process_kill_and_engine_switch() {
    crash_payload(true, false, true);
}
#[test]
fn maximum_value_replicates_and_survives_leader_loss() {
    failover_value(false, false, binary_value(MAX_VALUE));
}
#[test]
fn maximum_native_value_migrates_and_scans_both_directions() {
    migration_values(true, true);
}
