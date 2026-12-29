use super::*;
use mako_rocksdb::{HistoryLimit, HistoryOptions, HistoryWindow, MakoTimestamp};
use retention::wait;

fn members() -> Vec<ApplicationOptions> {
    let mut apps = catalog();
    for app in &mut apps {
        app.masstree = false;
        app.history.window = Some(HistoryWindow::KeepAll);
    }
    apps
}

fn check_cut(db: &DB, before: MakoTimestamp, cut: MakoTimestamp, value: &[u8]) {
    assert!(cut > before);
    assert!(matches!(db.snapshot_at(before), Err(e) if e.kind() == ErrorKind::SnapshotTooOld));
    let at = db.snapshot_at(cut).unwrap();
    assert_eq!(at.get(b"key").unwrap().unwrap(), value);
    assert_eq!(at.get(b"gone").unwrap(), None);
    assert_eq!(db.get(b"gone").unwrap(), None);
    verify(db, Some(value), value);
}

fn overwrite(db: &DB, last: &[u8]) -> MakoTimestamp {
    write(db, b"earlier");
    db.put(b"gone", b"stale").unwrap();
    let before = db.snapshot().timestamp().unwrap();
    write(db, last);
    db.delete(b"gone").unwrap();
    before
}

#[test]
#[cfg(feature = "s3-sim")]
fn simulated_members_keep_their_cutoffs_on_reopen() {
    let dir = Directory::new();
    let mut apps = cloud_apps(&dir.0);
    for app in &mut apps {
        app.history.window = Some(HistoryWindow::KeepAll);
    }
    let group = DatabaseGroup::open(options(&dir.0, true), apps.clone()).unwrap();
    let cuts = [22, 33].map(|id| {
        let db = group.database(id).unwrap();
        let before = overwrite(&db, b"kept");
        let pin = db.snapshot_at(before).unwrap();
        db.set_history_window(HistoryWindow::Seconds(0)).unwrap();
        assert_eq!(wait(&db, |s| s.cutoff >= before).cutoff, before);
        assert_eq!(pin.get(b"gone").unwrap().unwrap(), b"stale");
        drop(pin);
        let cut = wait(&db, |s| s.cutoff > before).cutoff;
        (id, before, cut)
    });
    group.checkpoint().unwrap();
    drop(group);
    let group = DatabaseGroup::open(options(&dir.0, false), apps).unwrap();
    for (id, before, cut) in cuts {
        check_cloud(&dir.0, id, "local");
        let db = group.database(id).unwrap();
        assert_eq!(db.history_status().unwrap().cutoff, cut);
        check_cut(&db, before, cut, b"kept");
    }
}

#[test]
fn independent_windows_pins_and_idle_member_survive_shared_checkpoint() {
    let dir = Directory::new();
    let mut apps = members();
    apps[0].history = HistoryOptions::default();
    apps[1].history.max_snapshot_age_seconds = Some(91);
    apps[2].history.max_snapshot_age_seconds = Some(0);
    assert!(
        matches!(DatabaseGroup::open(options(&dir.0, true), apps.clone()),
        Err(e) if e.kind() == ErrorKind::InvalidArgument)
    );
    assert!(!dir.0.join("GROUP.creating").exists());
    apps[2].history.max_snapshot_age_seconds = Some(120);
    let group = DatabaseGroup::open(options(&dir.0, true), apps.clone()).unwrap();
    let a = group.database(11).unwrap();
    let b = group.database(22).unwrap();
    let c = group.database(33).unwrap();
    assert_eq!(
        a.history_status().unwrap().window,
        HistoryWindow::Seconds(300)
    );
    assert_eq!(b.history_status().unwrap().max_snapshot_age_seconds, 91);
    a.set_history_window(HistoryWindow::KeepAll).unwrap();
    let old_a = overwrite(&a, b"A");
    let pin = a.snapshot_at(old_a).unwrap();
    let old_b = overwrite(&b, b"B");
    let old_c = overwrite(&c, b"C");
    a.set_history_window(HistoryWindow::Seconds(0)).unwrap();
    c.set_history_window(HistoryWindow::Seconds(0)).unwrap();
    let a_status = wait(&a, |s| s.cutoff >= old_a);
    assert_eq!(a_status.cutoff, old_a);
    assert_eq!(a_status.held_by, HistoryLimit::OpenSnapshot);
    assert_eq!(a_status.oldest_snapshot, Some(old_a));
    // No more work was sent to C. Neither A's pin nor B's unlimited
    // window can hold back C. B keeps the overwritten row and the delete.
    let cut_c = wait(&c, |s| {
        s.cutoff > old_c && s.held_by == HistoryLimit::CaughtUp
    })
    .cutoff;
    assert_eq!(b.history_status().unwrap().open_snapshots, 0);
    assert_eq!(b.history_status().unwrap().cutoff, MakoTimestamp::ZERO);
    assert_eq!(pin.get(b"gone").unwrap().unwrap(), b"stale");
    assert_eq!(pin.get(b"key").unwrap().unwrap(), b"earlier");
    check_cut(&c, old_c, cut_c, b"C");
    drop(pin);
    let cut_a = wait(&a, |s| {
        s.cutoff > old_a && s.held_by == HistoryLimit::CaughtUp
    })
    .cutoff;
    a.set_max_snapshot_age_seconds(70).unwrap();
    group.checkpoint().unwrap();
    b.set_max_snapshot_age_seconds(100).unwrap();
    drop((a, b, c, group));
    apps.reverse();
    let group = DatabaseGroup::open(options(&dir.0, false), apps).unwrap();
    let a = group.database(11).unwrap();
    let b = group.database(22).unwrap();
    let c = group.database(33).unwrap();
    assert_eq!(a.history_status().unwrap().cutoff, cut_a);
    assert_eq!(a.history_status().unwrap().max_snapshot_age_seconds, 70);
    assert_eq!(
        a.history_status().unwrap().window,
        HistoryWindow::Seconds(0)
    );
    assert_eq!(c.history_status().unwrap().cutoff, cut_c);
    assert_eq!(c.history_status().unwrap().max_snapshot_age_seconds, 120);
    assert_eq!(b.history_status().unwrap().window, HistoryWindow::KeepAll);
    assert_eq!(b.history_status().unwrap().max_snapshot_age_seconds, 100);
    assert_eq!(
        b.snapshot_at(old_b).unwrap().get(b"gone").unwrap().unwrap(),
        b"stale"
    );
    check_cut(&a, old_a, cut_a, b"A");
    check_cut(&c, old_c, cut_c, b"C");
}

#[test]
#[cfg(feature = "native-fixtures")]
fn recover_routed_advance_at_each_durability_step() {
    crash(false);
}

#[test]
#[cfg(all(feature = "native-fixtures", feature = "masstree-engine"))]
fn recover_masstree_advance_at_each_durability_step() {
    crash(true);
}

#[cfg(feature = "native-fixtures")]
fn crash(accelerated: bool) {
    let catalog = || {
        let mut apps = members();
        apps[0].masstree = accelerated;
        apps
    };
    retention::kill_at_advances(
        accelerated,
        |path| {
            let group = DatabaseGroup::open(options(&path.join("data"), true), catalog()).unwrap();
            let a = group.database(11).unwrap();
            let b = group.database(22).unwrap();
            let old = overwrite(&a, b"A");
            let keep = overwrite(&b, b"B");
            group.checkpoint().unwrap();
            b.set_max_snapshot_age_seconds(123).unwrap();
            fs::write(
                path.join("timestamps"),
                [old.to_be_bytes(), keep.to_be_bytes()].concat(),
            )
            .unwrap();
            a.set_history_window(HistoryWindow::Seconds(0)).unwrap();
            // Keep both handles alive even if the worker pauses inside apply.
            std::thread::sleep(TIMEOUT * 2);
        },
        |path| {
            let times = fs::read(path.join("timestamps")).unwrap();
            let time = |s: &[u8]| MakoTimestamp::from_be_bytes(s.try_into().unwrap()).unwrap();
            let group = DatabaseGroup::open(options(&path.join("data"), false), catalog()).unwrap();
            let a = group.database(11).unwrap();
            let b = group.database(22).unwrap();
            check_cut(
                &a,
                time(&times[..16]),
                a.history_status().unwrap().cutoff,
                b"A",
            );
            assert_eq!(b.history_status().unwrap().cutoff, MakoTimestamp::ZERO);
            assert_eq!(b.history_status().unwrap().max_snapshot_age_seconds, 123);
            assert_eq!(
                b.snapshot_at(time(&times[16..]))
                    .unwrap()
                    .get(b"key")
                    .unwrap()
                    .unwrap(),
                b"earlier"
            );
            group.checkpoint().unwrap();
        },
    );
}

#[test]
fn new_replica_installs_member_floors_and_ordinary_suffix_then_reopens() {
    replicate(false);
}

#[test]
#[cfg(feature = "masstree-engine")]
fn new_replica_reopens_mixed_members_with_independent_history() {
    replicate(true);
}

fn replicate(accelerated: bool) {
    let dir = Directory::new();
    let peers = peers();
    let start = |id: u16, create| {
        let mut opts = options(&dir.0.join(id.to_string()), create);
        opts.replication = Some(ReplicationOptions {
            group_id: 1759,
            replica_id: id,
            initial_voters: vec![1, 2, 3],
            peers: peers.clone(),
        });
        let mut apps = members();
        apps[0].masstree = accelerated;
        apps[1].masstree = accelerated;
        DatabaseGroup::open(opts, apps).unwrap()
    };
    let mut groups = [Some(start(1, true)), Some(start(2, true)), None];
    let (first, term) = leader(&groups, 0);
    let group = groups[first].as_ref().unwrap();
    let a = group.database(11).unwrap();
    let b = group.database(22).unwrap();
    let c = group.database(33).unwrap();
    let old_a = overwrite(&a, b"A");
    let old_b = overwrite(&b, b"B");
    let old_c = overwrite(&c, b"C");
    // Leave A pinned exactly on an anchor until the first image is frozen.
    let pin = a.snapshot_at(old_a).unwrap();
    a.set_history_window(HistoryWindow::Seconds(0)).unwrap();
    c.set_history_window(HistoryWindow::Seconds(0)).unwrap();
    let cut_c = wait(&c, |s| s.cutoff > old_c).cutoff;
    assert_eq!(wait(&a, |s| s.cutoff >= old_a).cutoff, old_a);
    b.set_max_snapshot_age_seconds(91).unwrap();
    let cut = group.checkpoint().unwrap().0;
    a.wait_ready(TIMEOUT).unwrap();
    assert_eq!(pin.get(b"gone").unwrap().unwrap(), b"stale");
    drop(pin);
    let cut_a = wait(&a, |s| s.cutoff > old_a).cutoff;
    a.set_history_window(HistoryWindow::KeepAll).unwrap();
    b.put(b"suffix", b"after checkpoint").unwrap();
    let end = a.check_authority(TIMEOUT).unwrap().committed_index;
    assert!(end > cut);
    drop((a, b, c));

    let verify_copies = |groups: &[Option<DatabaseGroup>]| {
        let deadline = Instant::now() + TIMEOUT;
        for group in groups.iter().flatten() {
            let a = group.database(11).unwrap();
            loop {
                let status = a.replica_status().unwrap();
                if status.healthy && status.applied_index >= end {
                    break;
                }
                assert!(Instant::now() < deadline, "{status:?}");
                std::thread::sleep(Duration::from_millis(25));
            }
            for (id, cutoff, window, age) in [
                (11, cut_a, HistoryWindow::KeepAll, 600),
                (22, MakoTimestamp::ZERO, HistoryWindow::KeepAll, 91),
                (33, cut_c, HistoryWindow::Seconds(0), 600),
            ] {
                let status = group.database(id).unwrap().history_status().unwrap();
                assert_eq!(
                    (
                        status.cutoff,
                        status.window,
                        status.max_snapshot_age_seconds
                    ),
                    (cutoff, window, age)
                );
            }
        }
    };
    groups[2] = Some(start(3, true));
    verify_copies(&groups);
    let check_leader = |group: &DatabaseGroup| {
        check_cut(&group.database(11).unwrap(), old_a, cut_a, b"A");
        check_cut(&group.database(33).unwrap(), old_c, cut_c, b"C");
        let b = group.database(22).unwrap();
        assert_eq!(b.get(b"suffix").unwrap().unwrap(), b"after checkpoint");
        assert_eq!(
            b.snapshot_at(old_b).unwrap().get(b"gone").unwrap().unwrap(),
            b"stale"
        );
    };
    // Stop the old leader. The two survivors must include the fresh copy.
    crash_handle(groups[first].take());
    let (next, _) = leader(&groups, term);
    check_leader(groups[next].as_ref().unwrap());
    crash_handle(groups);

    let groups = [1, 2, 3].map(|id| Some(start(id, false)));
    let (next, _) = leader(&groups, 0);
    verify_copies(&groups);
    check_leader(groups[next].as_ref().unwrap());
    crash_handle(groups);

    #[cfg(feature = "native-fixtures")]
    for (id, cutoff) in [(11, cut_a), (22, MakoTimestamp::ZERO), (33, cut_c)] {
        let read = |node| {
            let raw = layout::reopen(&dir.0.join(format!("{node}/databases/{id}")), true);
            let meta = raw.cf_handle("__mako_internal_v2").unwrap();
            let mark = raw.get_cf(meta, [0, 16]).unwrap().unwrap();
            assert_eq!(&mark[..16], &cutoff.to_be_bytes());
            let receipt = raw.get_cf(meta, [0, 17]).unwrap().unwrap();
            let history = raw.get_cf(meta, [0, 10, 7]).unwrap().unwrap();
            let rows = ["default", "other"].map(|family| retention::retained(&raw, family, cutoff));
            assert_eq!(
                rows.each_ref().map(Vec::len),
                if id == 22 { [5, 2] } else { [1, 1] }
            );
            (mark, receipt, history, rows)
        };
        let expected = read(1);
        assert_eq!(read(2), expected);
        assert_eq!(read(3), expected);
    }
}
