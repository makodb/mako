//! Public, stopped-store checks. The native runner gives each case its own
//! process, including the RocksDB and journal workers counted in /proc/self/io.
use super::*;

#[test]
fn checkpoint_installs_a_previously_unflushed_history_cutoff() {
    use mako_rocksdb::HistoryWindow;

    let dir = Directory::new();
    let root = dir.0.join("group");
    let members = group(&root, true).unwrap();
    let db = members.database(22).unwrap();
    db.put(b"hot", b"first").unwrap();
    db.put(b"hot", b"second").unwrap();
    let at = db.snapshot().timestamp().unwrap();
    db.set_history_window(HistoryWindow::Seconds(0)).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while db.history_status().unwrap().cutoff < at {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    // No further mark will wake the collector. A checkpoint publishes
    // the receipt and must revisit the outstanding native low itself.
    db.set_history_window(HistoryWindow::KeepAll).unwrap();
    let cutoff = db.history_status().unwrap().cutoff;
    members.checkpoint().unwrap();
    drop((db, members));

    // Inspect before Mako's normal startup reconciliation can repair it.
    let raw = layout::reopen(&root.join("databases/22"), true);
    let low = raw
        .get_full_history_ts_low(raw.cf_handle("default").unwrap())
        .unwrap();
    assert_eq!(
        low,
        (u128::from_be_bytes(cutoff.to_be_bytes()) + 1).to_be_bytes()
    );
}

fn largest_table(path: &Path) -> PathBuf {
    fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|s| s == "sst"))
        .max_by_key(|path| path.metadata().unwrap().len())
        .unwrap()
}

#[cfg(target_os = "linux")]
#[test]
fn covered_open_and_next_cut_do_not_read_unchanged_rows() {
    fn reads() -> u64 {
        fs::read_to_string("/proc/self/io")
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("rchar: "))
            .unwrap()
            .parse()
            .unwrap()
    }

    let dir = Directory::new();
    for mib in [4, 16] {
        let root = dir.0.join(mib.to_string());
        fs::create_dir(&root).unwrap();
        // Make a single large, incompressible row table without filling
        // the journal or the metadata family with a large write workload.
        let raw = layout::create(&data(&root), &["default"]);
        let mut bytes = vec![0; 64 << 10];
        let mut x = 0x2c15_0ce3_f743_2c11u64;
        for word in bytes.chunks_exact_mut(8) {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            word.copy_from_slice(&x.to_be_bytes());
        }
        for i in 0..mib * 16u64 {
            layout::seed(&raw, "default", &i.to_be_bytes(), &bytes);
        }
        raw.flush().unwrap();
        drop(raw);
        fork_seed(&root, b"before");
        let first = checkpoint(&root);
        let before = largest_table(&only_checkpoint(&log(&root)))
            .metadata()
            .unwrap();
        assert!(before.len() >= mib << 20 && before.nlink() >= 2);
        create(&root, Some(b"after"));

        let start = reads();
        let db = DB::open_default(data(&root)).unwrap();
        let opened = reads() - start;
        let status = db.replica_status().unwrap();
        assert_eq!(status.checkpoint_index, first.0);
        assert!(status.applied_index > first.0);
        assert_eq!(db.get(b"shared").unwrap().unwrap(), b"after");
        drop(db);

        let node = mako_runtime::node::RunningNode::start(config(&root)).unwrap();
        let start = reads();
        let second = node.store.log.checkpoint().unwrap();
        let sealed = reads() - start;
        assert!(second.0 > first.0);
        drop(node);
        let after = largest_table(&only_checkpoint(&log(&root)))
            .metadata()
            .unwrap();
        assert_eq!(
            (before.dev(), before.ino(), before.len()),
            (after.dev(), after.ino(), after.len())
        );
        // Fixed allowance for the log, metadata, table indexes and filters.
        // Even one pass over the smaller image exceeds it.
        let start = reads();
        let db = DB::open_default(data(&root)).unwrap();
        let exact = reads() - start;
        assert_eq!(db.replica_status().unwrap().applied_index, second.0);
        eprintln!("{mib} MiB row SST: open {opened} bytes, checkpoint {sealed} bytes, exact {exact} bytes");
        assert!(opened < 2 << 20 && sealed < 2 << 20 && exact < 2 << 20);
        assert_eq!(db.get(0u64.to_be_bytes()).unwrap().unwrap(), bytes);
        assert_eq!(db.get(b"shared").unwrap().unwrap(), b"after");
    }
}

#[test]
fn inventory_and_lengths_are_checked_even_with_applied_suffix() {
    let dir = Directory::new();
    let root = &dir.0;
    fork_seed(root, b"prefix");
    checkpoint(root);
    create(root, Some(b"suffix"));
    let image = only_checkpoint(&log(root));
    let table = largest_table(&image);
    let original = fs::read(&table).unwrap();
    // Never write through an SST link into the selected working store.
    fs::remove_file(&table).unwrap();
    let reject = || {
        let error = unchanged(&dir, || DB::open_default(data(root)));
        assert_eq!(error.kind(), ErrorKind::Corruption, "{error}");
    };
    reject();
    fs::write(&table, &original[..original.len() - 1]).unwrap();
    reject();
    fs::write(&table, [&original[..], &[0]].concat()).unwrap();
    reject();
    fs::write(&table, original).unwrap();
    let extra = image.join("unexpected.sst");
    fs::write(&extra, b"unexpected").unwrap();
    reject();
    fs::remove_file(&extra).unwrap();
    // This small file is used even when the selected data has a suffix.
    let marker = image.join("STO-CHECKPOINT");
    let mut bytes = fs::read(&marker).unwrap();
    bytes[0] ^= 1;
    fs::write(&marker, &bytes).unwrap();
    check(&dir, root, "checkpoint file STO-CHECKPOINT corrupt");
    bytes[0] ^= 1;
    fs::write(&marker, bytes).unwrap();
    let db = DB::open_default(data(root)).unwrap();
    assert_eq!(db.get(b"shared").unwrap().unwrap(), b"suffix");
}

#[test]
fn unused_damage_is_rejected_before_restore_or_enrollment() {
    let dir = Directory::new();
    let root = dir.0.join("current");
    let older = dir.0.join("older");
    fork_seed(&root, b"before");
    copy(&root, &older);
    create(&root, Some(b"cut"));
    checkpoint(&root);
    let image = only_checkpoint(&log(&root));
    let table = layout::reopen(&image, true)
        .live_files()
        .unwrap()
        .into_iter()
        .find(|table| table.column_family_name == "default")
        .unwrap();
    let name = table.name.trim_start_matches('/');
    let file = image.join(name);
    // Damage a data block in a detached copy. Leave the index and footer
    // readable, and the working store's copy entirely intact.
    let mut bytes = fs::read(&file).unwrap();
    fs::remove_file(&file).unwrap();
    bytes[0] ^= 1;
    fs::write(&file, &bytes).unwrap();
    let expected = format!("checkpoint file {name} corrupt");
    // At the exact cut these different inodes require a logical comparison.
    // The full check must precede that first use of the offered rows.
    check(&dir, &root, &expected);
    bytes[0] ^= 1;
    fs::write(&file, &bytes).unwrap();
    create(&root, Some(b"after"));
    bytes[0] ^= 1;
    fs::write(&file, bytes).unwrap();
    let db = DB::open_default(data(&root)).unwrap();
    assert_eq!(db.get(b"shared").unwrap().unwrap(), b"after");
    drop(db);
    let error = unchanged(&dir, || {
        mako_runtime::log::recovery_identity(&config(&root))
    });
    assert_eq!(error.code, mako_runtime::wire::ErrorCode::Corruption);
    assert!(error.message.contains(&expected), "{error}");
    replace(&older, &root);
    check(&dir, &older, &expected);
}
