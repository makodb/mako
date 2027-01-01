//! A matching head is necessary even for an idle member, and a matching
//! head alone cannot justify keeping different state at that position.
use super::*;
use mako_runtime::{log as recovery, wire};
use sto_core::protocol::sessions::Live;

const META: &str = "__mako_internal_v2";
const RECORD: &[u8] = &[0, 10, 7];
const RECEIPT: &[u8] = &[0, 17];

fn read(path: &Path, key: &[u8]) -> Vec<u8> {
    let raw = layout::reopen(path, true);
    raw.get_cf(raw.cf_handle(META).unwrap(), key)
        .unwrap()
        .unwrap()
}

fn damage_row(path: &Path) {
    let raw = layout::reopen(path, false);
    let mut bytes = raw.get_opt(b"shared", &layout::latest()).unwrap().unwrap();
    let time: [u8; 16] = bytes[..16].try_into().unwrap();
    assert_ne!(time, [0; 16]);
    assert!(bytes.len() > 29);
    bytes[29] ^= 1;
    raw.put_cf_with_ts(raw.cf_handle("default").unwrap(), b"shared", time, &bytes)
        .unwrap();
}

#[test]
fn equal_position_restore_checks_rows_results_and_live_sessions_before_writing() {
    let dir = Directory::new();
    let source = dir.0.join("original");
    fork_seed(&source, b"seed");
    let db = DB::open_default(data(&source)).unwrap();
    db.put(b"shared", b"updated").unwrap();
    crash_handle(db);
    let (index, _) = checkpoint(&source);
    let key = [&[0, 8][..], &index.to_be_bytes()].concat();
    let head = read(&data(&source), &key);
    for part in ["row", "outcome", "session", "missing native receipt"] {
        let root = dir.0.join(part);
        copy(&source, &root);
        let path = data(&root);
        if part == "row" {
            damage_row(&path);
        } else {
            let raw = layout::reopen(&path, false);
            let meta = raw.cf_handle(META).unwrap();
            let entry = |tag| {
                raw.iterator_cf(meta, rocksdb::IteratorMode::Start)
                    .map(Result::unwrap)
                    .find(|(k, _)| k.starts_with(&[0, 10, tag]))
                    .unwrap()
            };
            match part {
                "outcome" => raw.delete_cf(meta, entry(2).0).unwrap(),
                "session" => {
                    let (key, bytes) = entry(4);
                    let mut live: Live = wire::decode(&bytes).unwrap();
                    live.revision += 1;
                    raw.put_cf(meta, key, wire::encode(&live).unwrap()).unwrap();
                }
                _ => raw.delete_cf(meta, RECEIPT).unwrap(),
            }
        }
        assert_eq!(read(&path, &key), head);
        let reason = if part == "missing native receipt" {
            "history"
        } else {
            "equal-position checkpoint contents"
        };
        check(&dir, &root, reason);
    }
    assert_eq!(
        DB::open_default(data(&source))
            .unwrap()
            .get(b"shared")
            .unwrap()
            .unwrap(),
        b"updated"
    );
}

#[test]
fn matching_fingerprints_cannot_publish_a_different_staged_row() {
    let dir = Directory::new();
    let old = dir.0.join("old");
    let source = dir.0.join("source");
    fork_seed(&old, b"old");
    copy(&old, &source);
    create(&source, Some(b"updated"));
    let (index, term) = checkpoint(&source);
    let staged = old
        .join("data.mako")
        .join(format!("install-{index}-{term}"));
    let frozen = only_checkpoint(&log(&source));
    copy(&frozen, &staged);
    damage_row(&staged);
    let key = [&[0, 8][..], &index.to_be_bytes()].concat();
    assert_eq!(read(&frozen, &key), read(&staged, &key));
    replace(&old, &source);
    check(&dir, &old, "equal-position checkpoint contents");
}

#[test]
fn offline_enrollment_checks_reconstructed_rows_after_a_committed_suffix() {
    let dir = Directory::new();
    let root = dir.0.join("source");
    fork_seed(&root, b"before");
    let (cut, _) = checkpoint(&root);
    let db = DB::open_default(data(&root)).unwrap();
    db.put(b"shared", b"after").unwrap();
    let at = db.replica_status().unwrap().applied_index;
    assert!(at > cut);
    crash_handle(db);
    let path = data(&root);
    let key = [&[0, 8][..], &at.to_be_bytes()].concat();
    let head = read(&path, &key);
    damage_row(&path);
    assert_eq!(read(&path, &key), head);
    let cfg = config(&root);
    let error = unchanged(&dir, || recovery::recovery_identity(&cfg));
    assert_eq!(error.code, wire::ErrorCode::Corruption);
    assert!(
        error.message.contains("equal-position checkpoint contents"),
        "{error}"
    );
    // Restore the original byte and require the exact same suffix to enroll.
    damage_row(&path);
    recovery::recovery_identity(&cfg).unwrap();
}

#[test]
fn equal_final_history_commands_keep_their_real_predecessor_across_rebuild() {
    let dir = Directory::new();
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    fork_seed(&a, b"common");
    copy(&a, &b);
    let branch = |root: &Path, age| {
        let db = DB::open_default(data(root)).unwrap();
        db.set_max_snapshot_age_seconds(age).unwrap();
        db.set_max_snapshot_age_seconds(7200).unwrap();
        let at = db.replica_status().unwrap();
        db.put(b"later", b"same").unwrap();
        crash_handle(db);
        let (cut, term) = checkpoint(root);
        let path = data(root);
        let mark = read(&path, &[0, 16]);
        assert_eq!(&mark[..16], &[0; 16]);
        assert_eq!(mark[16..], at.applied_index.to_be_bytes());
        assert!(cut > at.applied_index);
        assert_eq!(read(&path, &[0, b'F']), cut.to_be_bytes());
        let raw = layout::reopen(&path, true);
        for prefix in [&[0, 8][..], &[0, 10, 1]] {
            let key = [prefix, &at.applied_index.to_be_bytes()].concat();
            assert_eq!(raw.get_cf(raw.cf_handle(META).unwrap(), key).unwrap(), None);
        }
        (at.term, at.applied_index, cut, term)
    };
    let positions = branch(&a, 30);
    assert_eq!(branch(&b, 60), positions);
    let path = data(&a);
    let record = read(&path, RECORD);
    let native = read(&path, RECEIPT);
    let foreign = read(&data(&b), RECORD);
    let other = read(&data(&b), RECEIPT);
    assert_eq!(&native[..8], &other[..8]);
    assert_ne!(native[8..], other[8..]);
    assert_ne!(record, foreign);
    let swap = |record: &[u8], receipt: &[u8]| {
        let raw = layout::reopen(&path, false);
        let meta = raw.cf_handle(META).unwrap();
        raw.put_cf(meta, RECORD, record).unwrap();
        raw.put_cf(meta, RECEIPT, receipt).unwrap();
    };
    for (r, n) in [(&foreign, &native), (&record, &other), (&foreign, &other)] {
        swap(r, n);
        check(&dir, &a, "history");
    }
    swap(&record, &native);
    let cfg = config(&a);
    let token = recovery::recovery_identity(&cfg).unwrap();
    // A retired descriptor with the right IDs and floor must fail before
    // opening the authority or creating the destination.
    let mut retired = serde_json::to_value(&token).unwrap();
    assert_eq!(retired["version"], 2);
    retired["version"] = 1.into();
    let retired = serde_json::from_value(retired).unwrap();
    let error = unchanged(&dir, || {
        recovery::rebuild(&cfg, &retired, &dir.0.join("obsolete"))
    });
    assert_eq!(error.code, wire::ErrorCode::Corruption);
    assert!(error.message.contains("rebuild authority"), "{error}");
    // Replay a suffix which contains no newer setting. The image must
    // supply the original witness for a command now older than the cut.
    let db = DB::open_default(&path).unwrap();
    assert_eq!(db.history_status().unwrap().max_snapshot_age_seconds, 7200);
    db.put(b"suffix", b"newer").unwrap();
    crash_handle(db);
    swap(&foreign, &other);
    check(&dir, &a, "history");
    swap(&record, &native);
    let destination = dir.0.join("rebuilt");
    let rebuilt = recovery::rebuild(&cfg, &token, &destination).unwrap();
    assert!(rebuilt.index > positions.2);
    for key in [RECORD, RECEIPT, &[0, 16], &[0, 10, 0], &[0, 10, 6]] {
        assert_eq!(read(&destination, key), read(&path, key));
    }
    let raw = layout::reopen(&destination, true);
    assert_eq!(layout::get(&raw, "default", b"suffix").unwrap(), b"newer");
    drop(raw);
    replace(&a, &b);
    let error = unchanged(&dir, || {
        recovery::rebuild(&cfg, &token, &dir.0.join("other"))
    });
    assert_eq!(error.code, wire::ErrorCode::Corruption);
    assert!(error.message.contains("history mismatch"), "{error}");
}

fn retire_empty_data(path: &Path) {
    assert_eq!(read(path, &[0, 1]), [0; 16]);
    let mut bytes = read(path, &[0, 0]);
    assert_eq!(&bytes[..8], b"STORDB04");
    bytes[..8].copy_from_slice(b"STORDB03");
    let raw = layout::reopen(path, false);
    raw.put_cf(raw.cf_handle(META).unwrap(), [0, 0], bytes)
        .unwrap();
}

#[test]
fn old_data_or_authority_cannot_replay_a_committed_first_entry() {
    for old_data in [true, false] {
        let dir = Directory::new();
        let root = &dir.0;
        bootstrap::stop(root, "bootstrap.first");
        let base = log(root).join("base");
        let db = rocksdb::DB::open_default(base).unwrap();
        assert_eq!(db.get(b"h").unwrap().unwrap()[10..], 1u64.to_le_bytes());
        if old_data {
            retire_empty_data(&data(root));
        } else {
            let mut header = db.get(b"a").unwrap().unwrap();
            assert_eq!(&header[8..19], b"raft-host/4");
            header[8..19].copy_from_slice(b"raft-host/3");
            db.put(b"a", header).unwrap();
        }
        drop(db);
        for create in [false, true] {
            let mut options = Options::default();
            options.create_if_missing(create);
            refused(&dir, ErrorKind::Corruption, "format", || {
                DB::open(&options, data(root))
            });
        }
    }
}

#[test]
fn idle_group_member_and_its_unapplied_image_require_the_current_format() {
    for image in [false, true] {
        let dir = Directory::new();
        let root = &dir.0;
        let databases = group(root, true).unwrap();
        databases.database(11).unwrap().put(b"k", b"v").unwrap();
        databases.checkpoint().unwrap();
        drop(databases);
        if image {
            // Change just the identity, without rotating any files in the seal.
            let idle = only_checkpoint(&root.join("log")).join("db-0000000000000021");
            assert_eq!(read(&idle, &[0, 1]), [0; 16]);
            let marker = idle.join("STO-CHECKPOINT");
            let mut bytes = fs::read(&marker).unwrap();
            assert!(bytes.starts_with(b"STO-CHECKPOINT-02"));
            bytes[b"STO-CHECKPOINT-0".len()] = b'1';
            fs::write(marker, bytes).unwrap();
            refused(
                &dir,
                ErrorKind::Corruption,
                "checkpoint file db-0000000000000021/STO-CHECKPOINT corrupt",
                || group(root, false),
            );
        } else {
            retire_empty_data(&root.join("databases/33"));
            refused(&dir, ErrorKind::Corruption, "format", || group(root, false));
        }
    }
}

#[test]
fn streamed_open_rejects_bad_early_entries_and_interior_receipts_before_writing() {
    let dir = Directory::new();
    let root = dir.0.join("source");
    let (at, control) = {
        let db = DB::open_default(data(&root)).unwrap();
        // The two settings below must be adjacent even across a history tick.
        db.set_history_window(mako_rocksdb::HistoryWindow::KeepAll)
            .unwrap();
        db.put(b"first", b"saved").unwrap();
        let at = db.replica_status().unwrap().applied_index;
        db.put(b"large", vec![7; 128 * 1024]).unwrap();
        db.set_checkpoint_bytes(101 << 20).unwrap();
        let control = db.replica_status().unwrap().applied_index;
        db.set_checkpoint_bytes(102 << 20).unwrap();
        assert_eq!(db.replica_status().unwrap().applied_index, control + 1);
        crash_handle(db);
        (at, control)
    };
    let key = [b"e".as_slice(), &at.to_be_bytes()].concat();
    let base = log(&root).join("base");
    let original = rocksdb::DB::open_default(&base).unwrap().get(&key).unwrap().unwrap();
    let mut invalid = original.clone();
    invalid[..8].fill(0);
    let mut bad_tag = original.clone();
    bad_tag[8] = 0xff;
    let mut bad_setting = original[..8].to_vec();
    bad_setting.extend_from_slice(&[3, 0, 0, 0, 0, 0, 0, 0, 0]);
    let mut bad_members = original[..8].to_vec();
    bad_members.extend_from_slice(&[2, 0]);
    for (value, why) in [
        (None, "was expected"),
        (Some(invalid), "positive and monotone"),
        (Some(bad_tag), "invalid log command"),
        (Some(bad_setting), "invalid log command"),
        (Some(bad_members), "unexpected end"),
    ] {
        {
            let journal = rocksdb::DB::open_default(&base).unwrap();
            match value {
                Some(value) => journal.put(&key, value).unwrap(),
                None => journal.delete(&key).unwrap(),
            }
        }
        check(&dir, &root, why);
    }
    rocksdb::DB::open_default(&base).unwrap().put(&key, original).unwrap();
    let path = data(&root);
    let receipt = [&[0, 10, 1][..], &at.to_be_bytes()].concat();
    let saved = read(&path, &receipt);
    {
        let raw = layout::reopen(&path, false);
        raw.delete_cf(raw.cf_handle(META).unwrap(), &receipt).unwrap();
    }
    check(&dir, &root, "replay prefix");
    {
        let raw = layout::reopen(&path, false);
        raw.put_cf(raw.cf_handle(META).unwrap(), &receipt, saved).unwrap();
    }
    // Forge both copies of the penultimate control receipt. The head and
    // the last data receipt still match. Only folding the controls catches it.
    let flip = || {
        let raw = layout::reopen(&path, false);
        let meta = raw.cf_handle(META).unwrap();
        for prefix in [&[0, 8][..], &[0, 10, 1]] {
            let key = [prefix, &control.to_be_bytes()].concat();
            let mut value = raw.get_cf(meta, &key).unwrap().unwrap();
            *value.last_mut().unwrap() ^= 1;
            raw.put_cf(meta, key, value).unwrap();
        }
    };
    flip();
    check(&dir, &root, &format!("journal history mismatch at position {control}"));
    flip();
    let db = DB::open_default(path).unwrap();
    assert_eq!(db.get(b"large").unwrap().unwrap(), vec![7; 128 * 1024]);
}
