//! Exercise the public API from each interrupted publication through the
//! first real cutoff, a cold reopen and the first learner's snapshot.
use super::*;
use mako_rocksdb::{HistoryOptions, HistoryWindow, MakoTimestamp, MembershipChange};
use std::{thread, time::Instant};

const WAIT: Duration = Duration::from_secs(45);

#[test]
fn a_settings_only_entry_is_already_beyond_creation() {
    let dir = Directory::new();
    let root = &dir.0;
    stop(root, "journal-pinned");
    let marker = root.join("data.mako/ADOPTING");
    let sealed = root.join("data.mako/CREATED");
    let record = fs::read(&marker).unwrap();
    let db = completed(root, "journal-pinned");
    db.set_history_window(HistoryWindow::KeepAll).unwrap();
    assert!(db.history_status().unwrap().cutoff.is_zero());
    assert_eq!(db.replica_status().unwrap().applied_index, 2);
    drop(db);

    // Even the exact, pinned creation record cannot authorize a retry now.
    assert_eq!(fs::read(&sealed).unwrap(), record);
    fs::rename(&sealed, &marker).unwrap();
    check(&dir, root, "bootstrap");
    fs::rename(marker, sealed).unwrap();
    let db = DB::open_default(data(root)).unwrap();
    assert_eq!(db.history_status().unwrap().window, HistoryWindow::KeepAll);
    assert_eq!(db.replica_status().unwrap().applied_index, 2);
}

#[test]
fn private_generations_cannot_contain_history_or_import_pages() {
    let mut settings = vec![0; 16];
    settings.extend_from_slice(&1u64.to_be_bytes());
    for (key, value) in [
        (&[0, 16][..], settings),
        (&[0, 10, 4], vec![1]),
        (&[0, 10, 7], vec![1]),
        (&[0, 17], vec![7; 40]),
        (&[0, 15], vec![7; 32]),
    ] {
        let dir = Directory::new();
        stop(&dir.0, "data-id");
        let generation = dir.0.join("data.mako/generation-0");
        {
            let raw = layout::reopen(&generation, false);
            let meta = raw.cf_handle("__mako_internal_v2").unwrap();
            assert_eq!(raw.get_cf(meta, key).unwrap(), None);
            raw.put_cf(meta, key, value).unwrap();
        }
        check(&dir, &dir.0, "private generation");
        assert!(!dir.0.join("data.mako/CURRENT").exists());
        {
            let raw = layout::reopen(&generation, false);
            let meta = raw.cf_handle("__mako_internal_v2").unwrap();
            raw.delete_cf(meta, key).unwrap();
        }
        drop(completed(&dir.0, "clean private generation"));
    }
}

#[test]
fn controller_and_intent() {
    exercise(CONTROLLER_CUTS);
}

#[test]
fn private_generation() {
    exercise(GENERATION_CUTS);
}

#[test]
fn selector_and_schema() {
    exercise(SELECTOR_CUTS);
}

#[test]
fn journal_allocation() {
    exercise(ALLOCATION_CUTS);
}

#[test]
fn journal_publication() {
    exercise(JOURNAL_CUTS);
}

#[test]
fn founding_entry_and_completion() {
    exercise(FIRST_ENTRY_CUTS);
}

#[test]
fn pinning_the_journal_rewrites_the_creation_record() {
    exercise(&[
        "marker-created:2",
        "marker-written:2",
        "marker-file:2",
        "marker-renamed:2",
    ]);
}

#[test]
fn adopted_families_across_the_move_and_seed_batches() {
    for point in [
        "validated",
        "renamed-source",
        "source-destination",
        "source-parent",
        "catalog:2",
        "metadata:2",
        "count:2",
        "origin",
    ] {
        let dir = Directory::new();
        {
            let raw = layout::create(&data(&dir.0), &["default", "other"]);
            layout::seed(&raw, "default", b"kept", b"seed");
            layout::seed(&raw, "other", b"untouched", b"anchor");
        }
        let case = Case {
            two_families: true,
            history: true,
            ..Case::default()
        };
        exercise_cut(&dir.0, point, case);
    }
}

fn exercise(points: &[&str]) {
    for &point in points {
        let dir = Directory::new();
        let case = Case {
            history: true,
            ..Case::default()
        };
        exercise_cut(&dir.0, point, case);
    }
}

fn exercise_cut(root: &Path, point: &str, case: Case) {
    eprintln!("history across creation cut {point}");
    case.stop(root, point);
    let generation = root.join("data.mako/generation-0");
    if generation.join("CURRENT").exists() {
        let raw = layout::reopen(&generation, true);
        if let Some(meta) = raw.cf_handle("__mako_internal_v2") {
            assert_eq!(raw.get_cf(meta, [0, 16]).unwrap(), None);
            assert_eq!(raw.get_cf(meta, [0, 10, 4]).unwrap(), None);
            assert_eq!(raw.get_cf(meta, [0, 10, 7]).unwrap(), None);
            assert_eq!(raw.get_cf(meta, [0, 17]).unwrap(), None);
        }
    }
    let open = |options: &Options, path: &Path| {
        if case.two_families {
            DB::open_cf(options, path, ["other"])
        } else {
            DB::open(options, path)
        }
    };
    let path = data(root);
    let marker = root.join("data.mako/ADOPTING");
    let sealed = root.join("data.mako/CREATED");
    // Both defaults differ from the stopped child. Only a cut before the
    // first intent needs permission to start a new creation.
    let mut options = Options::default();
    options.create_if_missing(!marker.exists() && !sealed.exists());
    options.set_history_window(HistoryWindow::Seconds(0));
    options.set_max_snapshot_age_seconds(120);
    let db = check_completed(open(&options, &path), root, point);
    let record = fs::read(&sealed).unwrap();
    let initial = db.history_status().unwrap();
    assert_eq!(initial.cutoff, MakoTimestamp::ZERO);
    assert_eq!(initial.window, HistoryWindow::Seconds(0));
    assert_eq!(initial.max_snapshot_age_seconds, 120);
    if case.two_families {
        assert_eq!(db.get(b"kept").unwrap().unwrap(), b"seed");
    }

    let insert = db.transaction();
    insert.put(b"kept", b"old").unwrap();
    insert.put(b"removed", b"old").unwrap();
    insert.commit().unwrap();
    let pin = db.snapshot();
    let old = pin.timestamp().unwrap();
    let update = db.transaction();
    update.put(b"kept", point.as_bytes()).unwrap();
    update.delete(b"removed").unwrap();
    update.commit().unwrap();
    let after = db.snapshot().timestamp().unwrap();
    assert_eq!(pin.get(b"kept").unwrap().unwrap(), b"old");
    assert_eq!(pin.get(b"removed").unwrap().unwrap(), b"old");
    assert!(db.history_status().unwrap().cutoff <= old);
    drop(pin);
    let deadline = Instant::now() + WAIT;
    let cutoff = loop {
        let status = db.history_status().unwrap();
        if status.cutoff >= after {
            break status.cutoff;
        }
        assert!(Instant::now() < deadline, "{point}: {status:?}");
        thread::sleep(Duration::from_millis(20));
    };
    // A live override is logged and must outlive both local defaults.
    db.set_history(HistoryOptions {
        window: Some(HistoryWindow::KeepAll),
        max_snapshot_age_seconds: Some(7200),
    })
    .unwrap();
    let check = |db: &DB| {
        let status = db.history_status().unwrap();
        assert_eq!(status.window, HistoryWindow::KeepAll);
        assert_eq!(status.max_snapshot_age_seconds, 7200);
        assert_eq!(status.cutoff, cutoff);
        assert!(matches!(db.snapshot_at(old), Err(e) if e.kind() == ErrorKind::SnapshotTooOld));
    };
    let check_rows = |db: &DB| {
        check(db);
        let at = db.snapshot_at(cutoff).unwrap();
        assert_eq!(at.get(b"kept").unwrap().unwrap(), point.as_bytes());
        assert_eq!(at.get(b"removed").unwrap(), None);
        if case.two_families {
            let other = db.cf_handle("other").unwrap();
            assert_eq!(at.get_cf(other, b"untouched").unwrap().unwrap(), b"anchor");
        }
    };
    check_rows(&db);
    drop(db);

    let founder = open(&Options::default(), &path).unwrap();
    check_rows(&founder);
    let s = founder.check_authority(WAIT).unwrap();
    let peer = Case::replica(2, &[2]).replica.unwrap().peers.pop().unwrap();
    let added = founder
        .change_membership(
            s.term,
            s.membership_index,
            MembershipChange::AddPeer(peer),
            WAIT,
        )
        .unwrap();
    let peer_root = root.join("learner");
    let target = data(&peer_root);
    let replica = added.learner_options(2).unwrap();
    // A joining replica seals an empty journal before receiving its image.
    // Stop there with the child's defaults and continue without create.
    Case {
        replica: Some(replica.clone()),
        ..case
    }
    .stop(&peer_root, "bootstrap.empty");
    assert!(peer_root.join("data.mako/ADOPTING").exists());
    options.create_if_missing(false);
    options.set_replication(replica).unwrap();
    let learner = open(&options, &target).unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        let state = learner.replica_status().unwrap();
        assert!(!state.serving, "{state:?}");
        // Installing the image can outlast the contact from SnapshotFinish.
        // In that case the next heartbeat restores health after publication.
        if state.checkpoint_index >= added.membership_index
            && state.applied_index >= added.committed_index
            && state.healthy
        {
            break;
        }
        assert!(Instant::now() < deadline, "{point}: {state:?}");
        thread::sleep(Duration::from_millis(20));
    }
    check(&learner);
    check_rows(&founder);
    drop((learner, founder));

    // The learner cannot serve reads. Compare its stopped native rows and
    // exact ordered history receipt with the founder, excluding local IDs.
    let read = |path: &Path| {
        let raw = layout::reopen(path, true);
        let meta = raw.cf_handle("__mako_internal_v2").unwrap();
        let mark = raw.get_cf(meta, [0, 16]).unwrap().unwrap();
        assert_eq!(&mark[..16], &cutoff.to_be_bytes());
        let index = u64::from_be_bytes(mark[16..].try_into().unwrap());
        assert!(index > 1);
        // The command's bounded witness survives even after both series
        // of per-entry receipts have been folded into a later checkpoint.
        let receipt = raw.get_cf(meta, [0, 17]).unwrap().unwrap();
        assert_eq!(receipt.len(), 40);
        let base = raw.get_cf(meta, [0, b'F']).unwrap();
        assert_eq!(base, raw.get_cf(meta, [0, 10, 6]).unwrap());
        let base = base.map_or(0, |v| u64::from_be_bytes(v.try_into().unwrap()));
        let at = |prefix: &[u8]| {
            raw.get_cf(meta, [prefix, &index.to_be_bytes()].concat()).unwrap()
        };
        if index < base {
            assert_eq!(at(&[0, 8]), None);
            assert_eq!(at(&[0, 10, 1]), None);
        } else {
            assert_eq!(at(&[0, 8]).unwrap(), receipt);
            let (term, digest): (u64, [u8; 32]) =
                mako_runtime::wire::decode(&at(&[0, 10, 1]).unwrap()).unwrap();
            assert_eq!(term.to_be_bytes(), receipt[..8]);
            assert_eq!(digest, receipt[8..]);
        }
        let history = raw.get_cf(meta, [0, 10, 7]).unwrap().unwrap();
        let low = raw
            .get_full_history_ts_low(raw.cf_handle("default").unwrap())
            .unwrap();
        assert_eq!(
            low,
            (u128::from_be_bytes(cutoff.to_be_bytes()) + 1).to_be_bytes()
        );
        assert_eq!(
            layout::get(&raw, "default", b"kept").unwrap(),
            point.as_bytes()
        );
        assert_eq!(layout::get(&raw, "default", b"removed"), None);
        if case.two_families {
            let other = raw.cf_handle("other").unwrap();
            assert_eq!(raw.get_full_history_ts_low(other).unwrap(), low);
            assert_eq!(layout::get(&raw, "other", b"untouched").unwrap(), b"anchor");
        }
        let kept = raw.get_opt(b"kept", &layout::latest()).unwrap().unwrap();
        (mark, receipt, history, kept)
    };
    assert_eq!(read(&path), read(&target));
    assert_ne!(data_identity(&path).0, data_identity(&target).0);
    assert_eq!(fs::read(sealed).unwrap(), record);
}
