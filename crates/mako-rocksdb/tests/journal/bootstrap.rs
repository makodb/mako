//! Stop the real public opener in a child. No native destructors run.
//! The parent opens the very same paths, including on every resumed cut.
use super::*;
use std::{os::unix::process::ExitStatusExt, process::Command};

const ROOT: &str = "MAKO_BOOTSTRAP_TEST_ROOT";
const SHARED: &str = "MAKO_BOOTSTRAP_TEST_SHARED";
const REPLICA: &str = "MAKO_BOOTSTRAP_TEST_REPLICA";
const TWO_FAMILIES: &str = "MAKO_BOOTSTRAP_TEST_TWO_FAMILIES";
const ACCELERATED: &str = "MAKO_BOOTSTRAP_TEST_MASSTREE";

#[derive(Default)]
struct Case {
    shared: bool,
    accelerated: bool,
    two_families: bool,
    replica: Option<ReplicationOptions>,
}

impl Case {
    fn replica(id: u16, voters: &[u16]) -> Self {
        let mut ids = voters.to_vec();
        if !ids.contains(&id) {
            ids.push(id);
        }
        let sockets: Vec<_> = (0..2 * ids.len())
            .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
            .collect();
        let peers = ids
            .into_iter()
            .zip(sockets.chunks_exact(2))
            .map(|(id, pair)| ReplicaPeer {
                id,
                raft_address: pair[0].local_addr().unwrap().to_string(),
                transaction_address: pair[1].local_addr().unwrap().to_string(),
            })
            .collect();
        Self {
            replica: Some(ReplicationOptions {
                group_id: 912,
                replica_id: id,
                initial_voters: voters.to_vec(),
                peers,
            }),
            ..Self::default()
        }
    }

    fn open(&self, root: &Path) -> Result<DB, Error> {
        self.open_with_limit(root, None)
    }

    fn open_with_limit(&self, root: &Path, limit: Option<u64>) -> Result<DB, Error> {
        if self.shared {
            let mut options = GroupOptions::new(root);
            options.create = !root.join("GROUP").exists() && !root.join("GROUP.creating").exists();
            options.replication = self.replica.clone();
            options.checkpoint_bytes = limit;
            let mut apps = [11, 22, 33].map(ApplicationOptions::new).to_vec();
            apps[0].masstree = self.accelerated;
            return DatabaseGroup::open(options, apps)?.database(11);
        }
        let mut options = Options::default();
        options.create_if_missing(true);
        options.set_masstree(self.accelerated);
        if let Some(bytes) = limit {
            options.set_checkpoint_bytes(bytes)?;
        }
        if let Some(r) = &self.replica {
            options.set_replication(r.clone())?;
        }
        if self.two_families {
            DB::open_cf(&options, data(root), ["other"])
        } else {
            DB::open(&options, data(root))
        }
    }

    fn stop(&self, root: &Path, point: &str) {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", "bootstrap::child", "--nocapture"])
            .env(ROOT, root);
        if self.shared {
            child.env(SHARED, "1");
        }
        if self.two_families {
            child.env(TWO_FAMILIES, "1");
        }
        if self.accelerated {
            child.env(ACCELERATED, "1");
        }
        if let Some(r) = &self.replica {
            let peers: Vec<_> = r
                .peers
                .iter()
                .map(|p| (p.id, &p.raft_address, &p.transaction_address))
                .collect();
            child.env(
                REPLICA,
                serde_json::to_string(&(r.group_id, r.replica_id, &r.initial_voters, peers))
                    .unwrap(),
            );
        }
        let (variable, cut, signal) = if let Some(name) = point.strip_prefix("store/") {
            (
                "MAKO_RAFT_CRASH",
                format!("bootstrap.{name}"),
                Some(libc::SIGKILL),
            )
        } else if point.contains('.') {
            (
                "RAFT_HOST_CRASH_POINT",
                point.to_owned(),
                Some(libc::SIGABRT),
            )
        } else {
            ("STO_ROCKS_ADOPTION_CRASH", point.to_owned(), None)
        };
        let out = child.env(variable, &cut).output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.signal(), signal, "{point}: {stderr}");
        match signal {
            None => assert_eq!(out.status.code(), Some(86), "{point}: {stderr}"),
            Some(libc::SIGABRT) => {
                assert!(stderr.contains(&format!("crash point {cut}")), "{stderr}")
            }
            _ => assert!(
                stderr.contains(&format!("crash {}", cut.split(':').next().unwrap())),
                "{stderr}"
            ),
        }
    }
}

#[test]
fn child() {
    let Some(root) = std::env::var_os(ROOT) else {
        return;
    };
    let replica = std::env::var(REPLICA).ok().map(|saved| {
        type Peers = Vec<(u16, String, String)>;
        let (group_id, replica_id, initial_voters, peers): (u64, u16, Vec<u16>, Peers) =
            serde_json::from_str(&saved).unwrap();
        ReplicationOptions {
            group_id,
            replica_id,
            initial_voters,
            peers: peers
                .into_iter()
                .map(|(id, raft_address, transaction_address)| ReplicaPeer {
                    id,
                    raft_address,
                    transaction_address,
                })
                .collect(),
        }
    });
    let case = Case {
        shared: std::env::var_os(SHARED).is_some(),
        accelerated: std::env::var_os(ACCELERATED).is_some(),
        two_families: std::env::var_os(TWO_FAMILIES).is_some(),
        replica,
    };
    let _db = case.open(Path::new(&root)).unwrap();
    panic!("missed bootstrap cut");
}

pub(super) fn stop(root: &Path, point: &str) {
    Case::default().stop(root, point);
}

fn completed(root: &Path, point: &str) -> DB {
    check_completed(DB::open_default(data(root)), root, point)
}

fn check_completed(opened: Result<DB, Error>, root: &Path, point: &str) -> DB {
    let db = opened.unwrap_or_else(|e| panic!("{point}: {e}"));
    let s = db.replica_status().unwrap();
    assert_eq!(
        (s.applied_index, s.committed_index, s.term),
        (1, 1, 1),
        "{point}"
    );
    assert_ne!(s.group_id.unwrap(), 0);
    assert_eq!(s.replica_id, Some(1));
    assert_eq!(s.voters, [1]);
    assert!(!root.join("data.mako/ADOPTING").exists());
    db
}

#[test]
fn committed_first_entry_survives_opening_again() {
    let dir = Directory::new();
    stop(&dir.0, "before-remove");
    assert!(dir.0.join("data.mako/ADOPTING").is_file());
    assert!(log(&dir.0).join("FORMAT").is_file());
    let db = completed(&dir.0, "before-remove");
    let s = db.replica_status().unwrap();
    db.put(b"k", b"v").unwrap();
    drop(db);
    let db = DB::open_default(data(&dir.0)).unwrap();
    assert_eq!(db.replica_status().unwrap().group_id, s.group_id);
    assert_eq!(db.get(b"k").unwrap().as_deref(), Some(b"v".as_slice()));
}

#[test]
fn pending_creation_requires_an_intact_data_wal() {
    for shared in [false, true] {
        let dir = Directory::new();
        let case = Case {
            shared,
            ..Case::default()
        };
        case.stop(&dir.0, "bootstrap.applied");
        let member = if shared { "databases/11" } else { "data" };
        assert!(dir.0.join(format!("{member}.mako/ADOPTING")).is_file());
        let wal = last_wal(&dir.0.join(member));
        cut_wal(&wal, wal.metadata().unwrap().len() as usize - 1);
        refused(&dir, ErrorKind::Corruption, "truncated", || {
            case.open(&dir.0)
        });
    }
}

#[test]
fn a_resumed_founder_finishes_publication_before_its_first_automatic_cut() {
    for shared in [false, true] {
        let case = Case {
            shared,
            ..Case::default()
        };
        for point in ["store/renamed", "bootstrap.first", "before-remove"] {
            let dir = Directory::new();
            let root = &dir.0;
            case.stop(root, point);
            let db = case.open_with_limit(root, Some(1)).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            let group = loop {
                let s = db.replica_status().unwrap();
                assert!(s.healthy && s.checkpoint_error.is_none(), "{point}: {s:?}");
                // Only the founding no-op and the setting can precede this cut.
                assert_eq!(
                    (s.committed_index, s.applied_index, s.checkpoint_bytes),
                    (2, 2, 1)
                );
                if s.checkpoint_index == 2 && !s.checkpointing {
                    assert_eq!(s.retained_log_bytes, 0);
                    break s.group_id.unwrap();
                }
                assert!(std::time::Instant::now() < deadline, "{point}: {s:?}");
                std::thread::sleep(Duration::from_millis(10));
            };
            if shared {
                assert!(root.join("GROUP").is_file());
                assert!(!root.join("GROUP.creating").exists());
                for id in [11, 22, 33] {
                    assert!(!root.join(format!("databases/{id}.mako/ADOPTING")).exists());
                }
            } else {
                assert!(!root.join("data.mako/ADOPTING").exists());
            }
            db.put(b"k", b"after bootstrap").unwrap();
            drop(db);
            let db = case.open(root).unwrap();
            let s = db.replica_status().unwrap();
            assert_eq!(s.group_id, Some(group));
            assert_eq!(s.checkpoint_bytes, 1);
            assert!(s.checkpoint_index >= 2);
            assert_eq!(db.get(b"k").unwrap().unwrap(), b"after bootstrap");
        }
    }
}

#[test]
fn data_publications_restart_at_each_cut() {
    for point in [
        "controller-created",
        "controller-locked",
        "controller",
        "marker-created",
        "marker-written",
        "marker-file",
        "marker-renamed",
        "marker",
        "generation",
        "moved",
        "native",
        "family",
        "catalog",
        "count",
        "data-id",
        "ready",
        "selector-created",
        "selector-written",
        "selector-file",
        "selector-renamed",
        "selector",
        "link-temp",
        "link-renamed",
        "link",
        "data-published",
        "schema",
        "schema-ready",
    ] {
        restart_at(point);
    }
}

#[test]
fn adoption_restarts_after_move_and_partial_batches() {
    // There is no per-row metadata backfill on timestamped CFs. Exercise
    // both partial and complete prefixes of the per-family count batches.
    let case = Case {
        two_families: true,
        ..Case::default()
    };
    for point in [
        "validated",
        "marker",
        "renamed-source",
        "source-destination",
        "source-parent",
        "moved",
        "native",
        "family",
        "catalog",
        "metadata",
        "metadata:2",
        "count",
        "origin",
        "data-id",
        "selector-renamed",
        "link-renamed",
        "store/header",
        "store/renamed",
        "bootstrap.first",
        "before-remove",
    ] {
        let dir = Directory::new();
        {
            let source = layout::create(&data(&dir.0));
            for k in 0..300u32 {
                layout::seed(&source, "default", &k.to_be_bytes(), &k.to_le_bytes());
            }
            layout::seed(&source, "other", b"key", b"value");
        }
        case.stop(&dir.0, point);
        if point == "source-destination" {
            // A new object at the old name is never a legitimate import cut.
            fs::create_dir(data(&dir.0)).unwrap();
            refused(
                &dir,
                ErrorKind::Corruption,
                "both source and private generation",
                || case.open(&dir.0),
            );
            fs::remove_dir(data(&dir.0)).unwrap();
        }
        let db = check_completed(case.open(&dir.0), &dir.0, point);
        let other = db.cf_handle("other").unwrap();
        assert_eq!(db.get_cf(other, b"key").unwrap().unwrap(), b"value");
        let rows: Vec<_> = db
            .iterator(mako_rocksdb::IteratorMode::Start)
            .map(Result::unwrap)
            .collect();
        assert_eq!(rows.len(), 300, "{point}");
        for (k, (key, value)) in (0..300u32).zip(rows) {
            assert_eq!(&*key, &k.to_be_bytes());
            assert_eq!(&*value, &k.to_le_bytes());
        }
    }
}

#[test]
fn journal_publications_restart_at_each_cut() {
    for point in [
        "store/parent",
        "store/lock",
        "bootstrap.allocation-file",
        "bootstrap.allocation-renamed",
        "bootstrap.allocated",
        "store/staging",
        "store/images",
        "store/base",
        "store/header",
        "store/flushed",
        "store/format-created",
        "store/format-written",
        "store/format",
        "store/staged",
        "store/renamed",
        "store/opened",
        "bootstrap.allocation-removed",
        "bootstrap.before-first",
        "bootstrap.first",
        "bootstrap.applied",
        "before-remove",
        "removed",
        "finished",
    ] {
        restart_at(point);
    }
}

// Each individual cut starts with a fresh directory. Before a publication
// exists there is no ID to compare. Once visible it must survive both the
// first write and a second, unmarked open.
fn restart_at(point: &str) {
    let dir = Directory::new();
    let root = &dir.0;
    stop(root, point);
    let generation = root.join("data.mako/generation-0");
    let before = if generation.join("CURRENT").exists() {
        let db = layout::reopen(&generation, true);
        db.cf_handle("__mako_internal_v2").and_then(|meta| {
            db.get_cf(meta, [0, b'J'])
                .unwrap()
                .map(|id| (id, db.get_cf(meta, [0, 0]).unwrap().unwrap()))
        })
    } else {
        None
    };
    let allocation = log(root).with_file_name(".log.allocating");
    let saved = if log(root).exists() {
        Some(journal_group(root, &before.as_ref().unwrap().0))
    } else if allocation.exists() {
        let bytes = fs::read(&allocation).unwrap();
        Some(u64::from_be_bytes(bytes[..8].try_into().unwrap()))
    } else {
        None
    };
    let db = completed(root, point);
    let group = db.replica_status().unwrap().group_id.unwrap();
    if let Some(saved) = saved {
        assert_eq!(group, saved, "{point}");
    }
    assert!(!allocation.exists(), "{point}");
    db.put(b"step", point.as_bytes()).unwrap();
    drop(db);
    let after = data_identity(&data(root));
    if let Some(before) = before {
        assert_eq!(after, before, "{point}");
    }
    assert_eq!(journal_group(root, &after.0), group, "{point}");
    let db = DB::open_default(data(root)).unwrap();
    assert_eq!(
        db.replica_status().unwrap().group_id,
        Some(group),
        "{point}"
    );
    assert_eq!(
        db.get(b"step").unwrap().unwrap(),
        point.as_bytes(),
        "{point}"
    );
}

fn data_identity(path: &Path) -> (Vec<u8>, Vec<u8>) {
    let db = layout::reopen(path, true);
    let meta = db.cf_handle("__mako_internal_v2").unwrap();
    let id = db.get_cf(meta, [0, b'J']).unwrap().unwrap();
    let format = db.get_cf(meta, [0, 0]).unwrap().unwrap();
    assert_eq!(id.len(), 32);
    assert_eq!(&format[..8], b"STORDB03");
    assert_eq!(&format[16..], b"mako.Hlc128BE.v1");
    (id, format)
}

fn journal_group(root: &Path, database: &[u8]) -> u64 {
    let mut path = log(root);
    if !path.exists() {
        path.set_file_name(".log.creating");
    }
    let reader =
        rocksdb::DB::open_for_read_only(&rocksdb::Options::default(), path.join("base"), false)
            .unwrap();
    assert_eq!(reader.get(b"d").unwrap().unwrap(), database);
    let header = reader.get(b"a").unwrap().unwrap();
    // Fixed-width bincode string length, header tag and group.
    let tag = b"raft-host/3";
    assert_eq!(&header[..8], &(tag.len() as u64).to_le_bytes());
    let end = 8 + tag.len();
    assert_eq!(&header[8..end], tag);
    let group = u64::from_le_bytes(header[end..end + 8].try_into().unwrap());
    assert_ne!(group, 0);
    group
}

#[test]
fn interrupted_founder_keeps_its_ids_and_layout_through_growth() {
    use mako_rocksdb::MembershipChange;
    use std::{thread, time::Instant};

    let dir = Directory::new();
    let root = &dir.0;
    let generation = root.join("data.mako/generation-0");
    for point in [
        "controller-created",
        "controller-locked",
        "controller",
        "marker-created",
        "marker-written",
        "marker-file",
        "marker-renamed",
        "marker",
        "generation",
        "native",
        "family",
        "catalog",
        "count",
        "data-id",
    ] {
        stop(root, point);
    }
    let original = data_identity(&generation);
    let marker = root.join("data.mako/ADOPTING");
    assert!(fs::read(&marker).unwrap().starts_with(&original.1));
    for point in [
        "selector-created",
        "selector-written",
        "selector-file",
        "selector-renamed",
        "link-temp",
        "link-renamed",
        "schema",
        "schema-ready",
        "store/parent",
        "store/lock",
        "bootstrap.allocation-file",
        "bootstrap.allocation-renamed",
    ] {
        stop(root, point);
        assert_eq!(data_identity(&generation), original, "{point}");
    }
    let allocation = log(root).with_file_name(".log.allocating");
    let record = fs::read(&allocation).unwrap();
    let group = u64::from_be_bytes(record[..8].try_into().unwrap());
    assert_ne!(group, 0);
    for point in [
        "bootstrap.allocated",
        "store/staging",
        "store/images",
        "store/base",
        "store/header",
    ] {
        stop(root, point);
        assert_eq!(fs::read(&allocation).unwrap(), record, "{point}");
        assert_eq!(data_identity(&generation), original, "{point}");
    }
    assert_eq!(journal_group(root, &original.0), group);
    for point in [
        "store/flushed",
        "store/format-created",
        "store/format-written",
        "store/format",
        "store/staged",
        "store/renamed",
        "store/opened",
        "bootstrap.allocation-removed",
        "bootstrap.before-first",
        "bootstrap.first",
        "bootstrap.applied",
        "before-remove",
        "removed",
    ] {
        stop(root, point);
        assert_eq!(journal_group(root, &original.0), group, "{point}");
        assert_eq!(data_identity(&generation), original, "{point}");
    }
    let founder = completed(root, "after all publications");
    assert!(!allocation.exists());
    assert_eq!(founder.replica_status().unwrap().group_id, Some(group));
    founder.put(b"before", b"restart").unwrap();
    drop(founder);
    assert_eq!(data_identity(&data(root)), original);
    let founder = DB::open_default(data(root)).unwrap();
    assert_eq!(founder.get(b"before").unwrap().unwrap(), b"restart");

    let wait = Duration::from_secs(45);
    let mut replicas = Vec::new();
    for id in [2, 3] {
        let peer = Case::replica(id, &[id])
            .replica
            .unwrap()
            .peers
            .pop()
            .unwrap();
        let s = founder.check_authority(wait).unwrap();
        let added = founder
            .change_membership(
                s.term,
                s.membership_index,
                MembershipChange::AddPeer(peer),
                wait,
            )
            .unwrap();
        assert_eq!(added.group_id, Some(group));
        let mut options = Options::default();
        options.create_if_missing(true);
        options
            .set_replication(added.learner_options(id).unwrap())
            .unwrap();
        let replica = DB::open(&options, root.join(format!("replica-{id}"))).unwrap();
        let start = Instant::now();
        loop {
            let s = founder.replica_status().unwrap();
            if s.voters.contains(&id) {
                break;
            }
            let learner = replica.replica_status().unwrap();
            assert_eq!(learner.group_id, Some(group));
            if learner.checkpoint_index >= added.membership_index
                && learner.applied_index >= s.committed_index
            {
                if let Err(e) = founder.change_membership(
                    s.term,
                    s.membership_index,
                    MembershipChange::Promote(id),
                    wait,
                ) {
                    assert!(
                        matches!(
                            e.kind(),
                            ErrorKind::Busy | ErrorKind::TryAgain | ErrorKind::Incomplete
                        ),
                        "{e}"
                    );
                }
            }
            assert!(start.elapsed() < wait, "{s:?} {learner:?}");
            thread::sleep(Duration::from_millis(20));
        }
        replicas.push(replica);
    }
    assert_eq!(founder.check_authority(wait).unwrap().voters, [1, 2, 3]);
    founder.put(b"after", b"growth").unwrap();
    drop(founder);
    for replica in replicas {
        assert_eq!(replica.replica_status().unwrap().group_id, Some(group));
    }
    assert_eq!(data_identity(&data(root)), original);
    assert_eq!(journal_group(root, &original.0), group);
}

#[test]
fn repeated_stops_finish_the_same_publications() {
    let dir = Directory::new();
    let root = &dir.0;
    for n in 1..=root.ancestors().count() {
        stop(root, &format!("controller-parent:{n}"));
    }
    for point in ["marker", "generation", "catalog", "data-id"] {
        stop(root, point);
    }
    let (original, format) = data_identity(&root.join("data.mako/generation-0"));
    assert_eq!(original.len(), 32);
    for point in [
        "selector-file",
        "selector-renamed",
        "link-temp",
        "schema",
        "store/base",
        "store/header",
        "store/staged",
        "store/renamed",
    ] {
        stop(root, point);
    }
    let id = fs::read(log(root).join("base/IDENTITY")).unwrap();
    for n in 1..=log(root).ancestors().count() {
        stop(root, &format!("store/directory:{n}"));
    }
    for point in [
        "store/opened",
        "bootstrap.before-first",
        "bootstrap.first",
        "bootstrap.applied",
        "before-remove",
        "before-remove",
        "removed",
    ] {
        stop(root, point);
    }
    drop(completed(root, "repeated stops"));
    assert_eq!(fs::read(log(root).join("base/IDENTITY")).unwrap(), id);
    assert_eq!(data_identity(&data(root)), (original.clone(), format));
    let db = rocksdb::DB::open_default(log(root).join("base")).unwrap();
    assert_eq!(db.get(b"c").unwrap().unwrap(), 1u64.to_le_bytes());
    let binding = db.get(b"d").unwrap().unwrap();
    assert_eq!(binding.len(), 32);
    assert_eq!(binding, original);
}

#[test]
fn founding_voter_resumes_before_readdress() {
    let dir = Directory::new();
    let root = &dir.0;
    let original = Case::replica(7, &[7]);
    let changed = Case::replica(7, &[7]);
    for point in ["data-id", "schema", "store/renamed", "bootstrap.first"] {
        original.stop(root, point);
    }
    let identity = fs::read(log(root).join("base/IDENTITY")).unwrap();
    for point in [
        "bootstrap.applied",
        "before-remove",
        "readdress.before-save",
        "readdress.saved",
    ] {
        changed.stop(root, point);
        assert_eq!(
            root.join("data.mako/ADOPTING").exists(),
            !point.starts_with("readdress.")
        );
    }
    let check = || {
        let s = changed.open(root).unwrap().replica_status().unwrap();
        assert_eq!(
            (s.applied_index, s.committed_index, s.membership_index),
            (2, 2, 2)
        );
        assert_eq!(s.replica_id, Some(7));
        assert_eq!(s.voters, [7]);
        assert_eq!(s.peers, changed.replica.as_ref().unwrap().peers);
        assert_ne!(s.group_id.unwrap(), 0);
        s.group_id
    };
    assert_eq!(check(), check());
    assert_eq!(fs::read(log(root).join("base/IDENTITY")).unwrap(), identity);
}

#[test]
fn shared_first_voter_finishes_its_manifest_before_readdress() {
    let dir = Directory::new();
    let root = &dir.0;
    let server = || Case {
        shared: true,
        ..Case::replica(7, &[7])
    };
    let original = server();
    let changed = server();
    for n in 1..root.ancestors().count() {
        original.stop(root, &format!("group-parent:{n}"));
    }
    original.stop(root, "member:2");
    let intent = fs::read(root.join("GROUP.creating")).unwrap();
    let group = u64::from_be_bytes(intent[..8].try_into().unwrap());
    assert_ne!(group, 0);
    assert_ne!(group, original.replica.as_ref().unwrap().group_id);
    for mut other in [Case::replica(7, &[7]), Case::replica(7, &[7, 8])] {
        other.shared = true;
        let config = other.replica.as_mut().unwrap();
        if config.initial_voters == [7] {
            config.group_id += 1;
        }
        refused(&dir, ErrorKind::Corruption, "founder", || other.open(root));
    }
    original.stop(root, "bootstrap.empty");
    let journal = root.join("log/base/IDENTITY");
    let identity = fs::read(&journal).unwrap();
    for point in [
        "sealed",
        "removed",
        "readdress.before-save",
        "readdress.saved",
    ] {
        changed.stop(root, point);
        let saved = point.starts_with("readdress.");
        assert_eq!(root.join("GROUP").is_file(), saved);
        assert_eq!(root.join("GROUP.creating").is_file(), !saved);
        if saved {
            for id in [11, 22, 33] {
                assert!(!root.join(format!("databases/{id}.mako/ADOPTING")).exists());
            }
        }
    }
    for _ in 0..2 {
        let db = changed.open(root).unwrap();
        db.wait_ready(Duration::from_secs(20)).unwrap();
        let s = db.replica_status().unwrap();
        // This provisioned group started with an empty Raft journal.
        // The first record is the address update. Elections may follow it.
        assert_eq!(s.membership_index, 1);
        assert_eq!((s.group_id, s.replica_id), (Some(group), Some(7)));
        assert_eq!(&fs::read(root.join("GROUP")).unwrap()[..8], &intent[..8]);
        assert_eq!(s.peers, changed.replica.as_ref().unwrap().peers);
        assert_eq!(fs::read(&journal).unwrap(), identity);
    }
}

#[test]
fn learner_and_preconfigured_voter_finish_before_raft_writes() {
    for (id, voters) in [(2, &[1][..]), (1, &[1, 2][..])] {
        let case = Case::replica(id, voters);
        let dir = Directory::new();
        let root = &dir.0;
        for point in [
            "marker",
            "data-id",
            "selector",
            "schema",
            "store/header",
            "store/renamed",
            "bootstrap.empty",
            "before-remove",
            "removed",
        ] {
            case.stop(root, point);
        }
        for _ in 0..2 {
            let s = case.open(root).unwrap().replica_status().unwrap();
            assert_eq!(s.group_id, Some(912));
            assert_eq!(s.replica_id, Some(id));
            assert_eq!(s.voters, voters);
            assert_eq!(s.awaiting_snapshot, id == 2, "{s:?}");
            assert_eq!((s.applied_index, s.committed_index), (0, 0));
            assert!(!s.serving);
        }
        fs::rename(log(root), root.join("hidden")).unwrap();
        refused(&dir, ErrorKind::Corruption, "log missing", || {
            case.open(root)
        });
    }
}

#[test]
fn pending_learner_cannot_turn_into_a_voter() {
    let dir = Directory::new();
    let learner = Case::replica(2, &[1]);
    learner.stop(&dir.0, "bootstrap.empty");
    refused(&dir, ErrorKind::Corruption, "founding authority", || {
        Case::replica(2, &[1, 2]).open(&dir.0)
    });
    let status = learner.open(&dir.0).unwrap().replica_status().unwrap();
    assert!(status.awaiting_snapshot && !status.serving);
}

#[test]
fn shared_catalog_and_member_cuts_recover() {
    let case = Case {
        shared: true,
        ..Case::default()
    };
    for point in [
        "group-root",
        "group-lease",
        "group-parents",
        "intent-created",
        "intent-written",
        "intent-file",
        "intent-renamed",
        "intent",
        "databases",
        "marker",
        "data-id",
        "selector",
        "member",
        "schema",
        "marker:2",
        "data-id:2",
        "selector:3",
        "schema:3",
        "store/header",
        "store/renamed",
        "bootstrap.first",
        "bootstrap.applied",
        "seal-created",
        "seal-written",
        "seal-file",
        "seal-renamed",
        "sealed",
        "before-remove",
        "removed",
        "finished",
        "group-renamed",
        "group",
    ] {
        let dir = Directory::new();
        let root = &dir.0;
        case.stop(root, point);
        let saved = ["GROUP.creating", "GROUP"]
            .map(|name| root.join(name))
            .into_iter()
            .find(|path| path.exists())
            .map(|path| fs::read(path).unwrap());
        let db = case.open(root).unwrap_or_else(|e| panic!("{point}: {e}"));
        let s = db.replica_status().unwrap();
        assert_eq!((s.applied_index, s.committed_index), (1, 1), "{point}");
        assert!(root.join("GROUP").is_file());
        let group = s.group_id.unwrap();
        assert_ne!(group, 0);
        assert_eq!(
            &fs::read(root.join("GROUP")).unwrap()[..8],
            &group.to_be_bytes()
        );
        if let Some(saved) = saved {
            assert_eq!(&saved[..8], &group.to_be_bytes(), "{point}");
        }
        assert!(!root.join("GROUP.creating").exists());
        for id in [11, 22, 33] {
            assert!(!root.join(format!("databases/{id}.mako/ADOPTING")).exists());
        }
    }
}

#[cfg(feature = "masstree-engine")]
#[test]
fn accelerated_first_receipt_survives_switch_to_direct_storage() {
    for shared in [false, true] {
        let case = Case {
            shared,
            accelerated: true,
            ..Case::default()
        };
        let dir = Directory::new();
        for point in [
            "schema",
            "bootstrap.first",
            "bootstrap.applied",
            "before-remove",
        ] {
            case.stop(&dir.0, point);
        }
        let direct = Case {
            shared,
            ..Case::default()
        };
        let db = direct.open(&dir.0).unwrap();
        let status = db.replica_status().unwrap();
        assert_eq!((status.committed_index, status.applied_index), (1, 1));
        db.put(b"k", b"after restart").unwrap();
        drop(db);
        assert_eq!(
            case.open(&dir.0).unwrap().get(b"k").unwrap().unwrap(),
            b"after restart"
        );
    }
}

#[test]
fn shared_learner_resumes_each_partial_marker_removal() {
    let mut case = Case::replica(2, &[1]);
    case.shared = true;
    let dir = Directory::new();
    let root = &dir.0;
    for point in [
        "intent",
        "selector",
        "selector",
        "selector",
        "schema",
        "store/renamed",
        "bootstrap.empty",
        "sealed",
    ] {
        case.stop(root, point);
    }
    let seal = fs::read(root.join("GROUP.creating")).unwrap();
    for id in [11, 22, 33] {
        let path = root.join(format!("databases/{id}.mako/ADOPTING"));
        assert!(path.is_file());
        case.stop(root, "removed");
        assert!(!path.exists());
        assert_eq!(fs::read(root.join("GROUP.creating")).unwrap(), seal);
    }
    case.stop(root, "group-renamed");
    assert_eq!(fs::read(root.join("GROUP")).unwrap(), seal);
    for _ in 0..2 {
        let s = case.open(root).unwrap().replica_status().unwrap();
        assert!(s.awaiting_snapshot && !s.serving, "{s:?}");
        assert_eq!((s.applied_index, s.committed_index), (0, 0));
    }
}

#[test]
fn marker_never_authorizes_replaying_real_data_or_a_foreign_first_entry() {
    let dir = Directory::new();
    let a = dir.0.join("a");
    let b = dir.0.join("b");
    stop(&a, "bootstrap.first");
    stop(&b, "bootstrap.first");
    replace(&a, &b);
    check(&dir, &a, "journal database ID mismatch");
    fs::rename(log(&a), log(&b)).unwrap();
    fs::rename(a.join("original"), log(&a)).unwrap();
    let marker = a.join("data.mako/ADOPTING");
    let saved = fs::read(&marker).unwrap();
    let old = dir.0.join("old");
    copy(&a, &old);
    completed(&a, "original").put(b"key", b"retained").unwrap();
    fs::write(&marker, &saved).unwrap();
    check(&dir, &a, "bootstrap");
    // Restore only the position-zero data. The journal still contains later
    // records, so retrying is forbidden even if zero needs no receipt lookup.
    replace(&old, &a);
    check(&dir, &old, "bootstrap");
    fs::rename(log(&old), log(&a)).unwrap();
    fs::remove_file(marker).unwrap();
    let db = DB::open_default(data(&a)).unwrap();
    assert_eq!(db.get(b"key").unwrap().unwrap(), b"retained");
}

#[test]
fn first_entry_means_exactly_one_committed_founding_noop() {
    let dir = Directory::new();
    let root = &dir.0;
    stop(root, "bootstrap.first");
    let entry = |index: u64| [b"e".as_slice(), &index.to_be_bytes()].concat();
    let base = log(root).join("base");
    for mutation in [
        "payload",
        "vote",
        "sequence",
        "uncommitted",
        "tail",
        "term",
        "snapshot",
    ] {
        let db = rocksdb::DB::open_default(&base).unwrap();
        let h = db.get(b"h").unwrap().unwrap();
        let first = db.get(entry(1)).unwrap().unwrap();
        let mut hard = h.clone();
        let mut e = first.clone();
        assert_eq!(e[8..], [0]);
        match mutation {
            "payload" => e[8] = 1, // an empty application command is not a no-op
            "vote" => hard[8..10].copy_from_slice(&2u16.to_le_bytes()),
            "sequence" => db.put(b"c", 2u64.to_le_bytes()).unwrap(),
            "uncommitted" => hard[10..].copy_from_slice(&0u64.to_le_bytes()),
            "tail" => db.put(entry(2), &first).unwrap(),
            "snapshot" => db.put(b"s", [0; 19]).unwrap(),
            "term" => {
                hard[..8].copy_from_slice(&2u64.to_le_bytes());
                e[..8].copy_from_slice(&2u64.to_le_bytes());
            }
            _ => unreachable!(),
        }
        db.put(b"h", hard).unwrap();
        db.put(entry(1), e).unwrap();
        drop(db);
        check(
            &dir,
            root,
            if mutation == "snapshot" {
                "checkpoint"
            } else {
                "bootstrap"
            },
        );
        let db = rocksdb::DB::open_default(&base).unwrap();
        db.put(b"h", h).unwrap();
        db.put(entry(1), first).unwrap();
        db.put(b"c", 1u64.to_le_bytes()).unwrap();
        db.delete(entry(2)).unwrap();
        db.delete(b"s").unwrap();
    }
    completed(root, "restored first entry");
}

#[test]
fn no_missing_authority_even_with_a_pending_receipt() {
    let dir = Directory::new();
    let root = &dir.0;
    stop(root, "before-remove");
    fs::rename(log(root), root.join("hidden")).unwrap();
    check(&dir, root, "without its journal");
    fs::rename(root.join("hidden"), log(root)).unwrap();
    drop(completed(root, "restored journal"));
    fs::rename(log(root), root.join("hidden")).unwrap();
    check(&dir, root, "log missing");
    fs::rename(root.join("hidden"), log(root)).unwrap();
    completed(root, "restored established journal");
}

#[test]
fn pending_founder_cannot_adopt_another_allocation() {
    for point in ["bootstrap.allocated", "store/renamed"] {
        let dir = Directory::new();
        let a = dir.0.join("a");
        let b = dir.0.join("b");
        stop(&a, point);
        stop(&b, point);
        let allocation = log(&a).with_file_name(".log.allocating");
        let saved = fs::read(&allocation).unwrap();
        fs::copy(log(&b).with_file_name(".log.allocating"), &allocation).unwrap();
        check(&dir, &a, "pending founder allocation");
        fs::write(allocation, &saved).unwrap();
        let group = u64::from_be_bytes(saved[..8].try_into().unwrap());
        let db = completed(&a, point);
        assert_eq!(db.replica_status().unwrap().group_id, Some(group));
    }
}

#[test]
fn pending_group_checks_every_row_layout_before_opening_any_member() {
    for point in ["data-id:3", "member:3"] {
        let dir = Directory::new();
        let case = Case {
            shared: true,
            ..Case::default()
        };
        case.stop(&dir.0, point);
        let path = dir.0.join("databases/33.mako/ADOPTING");
        let saved = fs::read(&path).unwrap();
        let mut altered = saved.clone();
        assert!(altered[16..].starts_with(b"mako.Hlc128BE.v1"));
        altered[16] ^= 1;
        fs::write(&path, altered).unwrap();
        refused(&dir, ErrorKind::Corruption, "adoption identity", || {
            case.open(&dir.0)
        });
        fs::write(path, saved).unwrap();
        case.open(&dir.0).unwrap().put(b"k", b"v").unwrap();
    }
}

#[test]
fn interrupted_generation_cannot_lose_its_format_or_id_and_publish() {
    for key in [[0, 0], [0, b'J']] {
        let dir = Directory::new();
        stop(&dir.0, "data-id");
        let path = dir.0.join("data.mako/generation-0");
        let saved = data_identity(&path);
        let change = |restore| {
            let db = layout::reopen(&path, false);
            let meta = db.cf_handle("__mako_internal_v2").unwrap();
            if restore {
                db.put_cf(meta, key, if key[1] == 0 { &saved.1 } else { &saved.0 })
                    .unwrap();
            } else {
                db.delete_cf(meta, key).unwrap();
            }
        };
        change(false);
        check(&dir, &dir.0, "database ID");
        assert!(!dir.0.join("data.mako/CURRENT").exists());
        change(true);
        drop(completed(&dir.0, "repaired ownership batch"));
        assert_eq!(data_identity(&path), saved);
    }
}

#[test]
fn pending_group_must_match_its_catalog_and_journal() {
    let dir = Directory::new();
    let root = &dir.0;
    let case = Case {
        shared: true,
        ..Case::default()
    };
    case.stop(root, "member");
    let options = GroupOptions::new(root);
    refused(&dir, ErrorKind::Corruption, "catalog", || {
        DatabaseGroup::open(options, [11, 22, 44].map(ApplicationOptions::new).to_vec())
    });
    case.stop(root, "sealed");
    symlink("absent", root.join("GROUP")).unwrap();
    refused(&dir, ErrorKind::Corruption, "publication path", || {
        group(root, false)
    });
    fs::remove_file(root.join("GROUP")).unwrap();
    fs::rename(root.join("log"), root.join("hidden")).unwrap();
    refused(&dir, ErrorKind::Corruption, "journal", || {
        group(root, false)
    });
    fs::rename(root.join("hidden"), root.join("log")).unwrap();
    let db = group(root, true).unwrap().database(22).unwrap();
    db.put(b"key", b"value").unwrap();
    drop(db);
    fs::rename(root.join("GROUP"), root.join("GROUP.creating")).unwrap();
    refused(&dir, ErrorKind::Corruption, "bootstrap", || {
        group(root, false)
    });
    fs::rename(root.join("GROUP.creating"), root.join("GROUP")).unwrap();
    let db = group(root, false).unwrap().database(22).unwrap();
    assert_eq!(db.get(b"key").unwrap().unwrap(), b"value");
}

#[test]
fn temporary_read_and_write_failures_leave_creation_retryable() {
    let dir = Directory::new();
    let root = &dir.0;
    stop(root, "store/parent");
    symlink("absent", log(root)).unwrap();
    check(&dir, root, "dangling journal link");
    fs::remove_file(log(root)).unwrap();
    // The new journal needs to open its lock for writing. A directory in its
    // place forces EISDIR even when running as root inside the test container.
    let lock = log(root).with_file_name(".log.lock");
    fs::create_dir(&lock).unwrap();
    let error = DB::open_default(data(root)).err().unwrap();
    assert_eq!(error.kind(), ErrorKind::IOError, "{error}");
    assert!(root.join("data.mako/ADOPTING").is_file());
    assert!(!log(root).exists());
    fs::remove_dir(&lock).unwrap();
    stop(root, "bootstrap.first");
    let path = log(root).join("FORMAT");
    fs::rename(&path, root.join("saved")).unwrap();
    fs::create_dir(&path).unwrap();
    refused(&dir, ErrorKind::IOError, "directory", || {
        DB::open_default(data(root))
    });
    fs::remove_dir(&path).unwrap();
    fs::rename(root.join("saved"), path).unwrap();
    completed(root, "retried I/O");
}
