//! Exclusive offline recovery and checkpoint conversion. No listeners, Raft
//! elections or new decisions run here. The existing log lock stays held until
//! the source is dropped. A caller must quiesce the entire replica group before
//! converting engines; this is not a rolling-upgrade protocol.
use crate::{
    durable::Opened, inspection::Verified, snapshot, Config, HostError, JournalPlacement,
    LocalConfig, Position, StateMachine,
};
use raft_store::{journal::RocksLog, RealFs, Record, SnapRef};
use std::path::{Path, PathBuf};


#[derive(Clone)]
pub enum Mode {
    Local(LocalConfig),
    Replicated(Config),
}
impl Mode {
    fn root(&self) -> &Path {
        match self {
            Self::Local(c) => &c.directory,
            Self::Replicated(c) => &c.directory,
        }
    }
    fn config(&self) -> Config {
        match self {
            Self::Local(c) => c.as_raft(),
            Self::Replicated(c) => c.clone(),
        }
    }

}

pub struct Log {
    mode: Mode,
    disk: RocksLog,
    checked: Verified,
}
impl Log {
    pub fn open(mode: Mode) -> Result<Self, String> {
        Self::open_with_placement(mode, &JournalPlacement::Local)
    }
    /// Reopen an existing authority with its explicit journal placement.
    /// Creation remains disabled regardless of the caller's bootstrap flag.
    pub fn open_with_placement(mode: Mode, placement: &JournalPlacement) -> Result<Self, String> {
        Self::open_bound(mode, placement, None).map_err(|e| e.to_string())
    }
    /// Only offline recovery may consume raw evidence without a live plan.
    pub fn open_bound(
        mode: Mode,
        placement: &JournalPlacement,
        inspection: Option<crate::JournalInspection>,
    ) -> std::io::Result<Self> {
        let mut config = mode.config();
        config.create = false;
        let Opened { log: disk, checked } =
            Opened::offline(&config, &placement.existing_only(), inspection)?;
        Ok(Self {
            mode,
            disk,
            checked,
        })
    }
    pub fn committed(&self) -> Position {
        let index = self.disk.journal.state.hard.commit;
        Position {
            index,
            term: self.checked.commit_term,
        }
    }
    /// Offline rebuilds need no network configuration. Restore the original
    /// voters and startup setting from the authenticated, locked journal.
    pub fn founding(
        &self,
        placement: &JournalPlacement,
        root: &Path,
        application: Vec<u8>,
    ) -> std::io::Result<crate::Founding> {
        let header = &self.checked.header;
        crate::Founding::new(
            &header.original_config(self.mode.config()),
            placement,
            root,
            application,
            Some(header.group),
        )
    }

    /// The published snapshot boundary while this handle holds the journal
    /// lock. Callers that lost their initial state must require a real image
    /// here before constructing an empty application for `recover`.
    pub fn checkpoint_position(&self) -> Option<Position> {
        self.checked.image.as_ref().map(|image| image.reference.position)
    }
    pub fn committed_digest(&self) -> Result<[u8; 32], HostError> {
        Ok(self.checked.history.seal(self.committed().index).map_err(HostError::Corruption)?.fingerprint)
    }
    pub fn enroll(&mut self, key: [u8; 32]) -> Result<(), HostError> {
        self.disk.journal.enroll(key).map_err(HostError::Storage)
    }

    /// An unbound offline open only checks the reference and inventory.
    /// Reuse a full check only under the same immutable generation lease.
    pub fn verify_checkpoint(&self) -> Result<Position, HostError> {
        let image = self.checked.image.as_ref()
            .ok_or_else(|| HostError::Corruption("missing offline snapshot authority".into()))?;
        image.verify_recovery()?;
        Ok(image.reference.position)
    }

    /// Restore the published checkpoint and the committed suffix only.
    pub fn recover(&self, machine: &dyn StateMachine) -> Result<Position, HostError> {
        self.checked.replay(self.disk.journal.view(), &self.checked.history, machine)
    }
    /// The destination must be fresh and private to the converter. It is not
    /// usable until this returns success and the caller publishes its data/config.
    /// Hard state, vote, term and the entire uncommitted suffix stay unchanged.
    pub fn copy_checkpoint(
        &self,
        destination: &Path,
        machine: &dyn StateMachine,
    ) -> Result<Position, String> {
        if destination.exists() {
            return Err("conversion log destination already exists".into());
        }
        let position = self.committed();
        if position.index == 0 || machine.applied_position()? != position {
            return Err("conversion checkpoint must cover the exact committed cut".into());
        }
        // Conversion keeps the original voter, including its random group
        // ID, startup setting and the pre-install baseline of a learner.
        // Only the physical placement changes to a fresh local directory.
        let (identity, authority) = self.checked.header.authority()?;
        let mut target = RocksLog::open(
            destination,
            identity,
            &authority,
            true,
            self.mode.config().sync_writes,
        )?;
        self.disk.journal.copy_to(&mut target.journal)?;
        let image = snapshot::freeze(
            destination,
            self.checked.header.group,
            position,
            machine,
            &self.checked.membership,
            self.checked.origin,
            self.checked.history.seal(position.index)?,
        )?.finish(machine, None)?;
        let name = raft_store::images::write(
            &RealFs::with_sync_writes(true),
            &destination.join("images"),
            position.index,
            position.term,
            &crate::wire::encode(&image.reference)?,
        )
        .map_err(|e| e.to_string())?;
        let policy = self.checked.history.policy_change(self.checked.header.group, position.index);
        target.journal.persist_checkpoint(Record {
            snapshot: Some(SnapRef {
                index: position.index,
                term: position.term,
                image: Some(name),
                keep: true,
            }),
            ..Record::default()
        }, policy)?;
        target.journal.flush()?;
        let source = self.disk.journal.view();
        let copy = target.journal.view();
        if copy.state.hard != source.state.hard || copy.last() != source.last() {
            return Err("conversion changed log authority or its uncommitted suffix".into());
        }
        for i in position.index + 1..=source.last() {
            let old = source.entry(i).map_err(|e| e.to_string())?;
            let new = copy.entry(i).map_err(|e| e.to_string())?;
            if (old.term, old.command()) != (new.term, new.command()) {
                return Err("conversion changed log authority or its uncommitted suffix".into());
            }
        }
        Ok(position)
    }
    pub fn directory(&self) -> PathBuf {
        self.mode.root().to_owned()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use parking_lot::Mutex;
    use raft_store::{journal::encode_command, Hard};
    use std::{fs, io::Write};
    #[derive(Default)]
    pub(crate) struct Machine(Mutex<(Position, Vec<u8>)>);
    impl StateMachine for Machine {
        fn applied_position(&self) -> Result<Position, String> {
            Ok(self.0.lock().0)
        }
        fn apply(&self, p: Position, bytes: Option<&[u8]>) -> Result<(), String> {
            let mut state = self.0.lock();
            if p.index != state.0.index + 1 {
                return Err("gap".into());
            }
            state.0 = p;
            state.1.extend_from_slice(bytes.unwrap_or_default());
            Ok(())
        }
        fn create_checkpoint(&self, path: &Path, p: Position) -> Result<(), String> {
            let state = self.0.lock();
            if state.0 != p {
                return Err("cut mismatch".into());
            }
            fs::create_dir(path).map_err(|e| e.to_string())?;
            let mut file = fs::File::create(path.join("state")).map_err(|e| e.to_string())?;
            file.write_all(&crate::wire::encode(&*state)?)
                .and_then(|()| file.sync_all())
                .map_err(|e| e.to_string())?;
            fs::File::open(path)
                .and_then(|f| f.sync_all())
                .map_err(|e| e.to_string())
        }
        fn validate_checkpoint(&self, path: &Path, p: Position) -> Result<(), String> {
            let state: (Position, Vec<u8>) =
                crate::wire::decode(&fs::read(path.join("state")).map_err(|e| e.to_string())?)?;
            if state.0 != p {
                return Err("cut mismatch".into());
            }
            Ok(())
        }
        fn publish_checkpoint(&self, path: &Path, p: Position) -> Result<(), String> {
            self.validate_checkpoint(path, p)?;
            *self.0.lock() =
                crate::wire::decode(&fs::read(path.join("state")).map_err(|e| e.to_string())?)?;
            Ok(())
        }
    }
    #[test]
    fn startup_joins_workers_after_a_later_spawn_fails() {
        use crate::{runtime::FAIL_WORKER, Host, Peer};
        use std::{
            net::TcpListener,
            sync::{mpsc, Arc},
            thread,
            time::Duration,
        };
        const WAIT: Duration = Duration::from_secs(20);
        // Retirement, application, ordinary peer and snapshot peer workers.
        for started in [3, 2, 1, 0] {
            let root =
                std::env::temp_dir().join(format!("raft-spawn-{}-{started}", std::process::id()));
            fs::create_dir(&root).unwrap();
            let [port, standby] = [(); 2].map(|_| mako_test_ports::listener());
            let listen = port.local_addr().unwrap().to_string();
            let mut cfg = Config {
                node: 1,
                group: 88,
                listen: listen.clone(),
                directory: root.join("log"),
                create: true,
                peers: vec![
                    Peer {
                        id: 1,
                        address: listen.clone(),
                        endpoint: String::new(),
                    },
                    Peer {
                        id: 2,
                        address: standby.local_addr().unwrap().to_string(),
                        endpoint: String::new(),
                    },
                ],
                ..Default::default()
            };
            drop(port);
            let (held, exiting) = mpsc::sync_channel(1);
            let (resume, release) = mpsc::sync_channel(1);
            let (done, result) = mpsc::sync_channel(1);
            let first = cfg.clone();
            let opener = thread::spawn(move || {
                FAIL_WORKER.set(Some((
                    started,
                    Some(Box::new(move || {
                        held.send(()).unwrap();
                        release.recv_timeout(WAIT).unwrap();
                    })),
                )));
                done.send(
                    Host::start(first, Arc::new(Machine::default()))
                        .err()
                        .expect("spawn error"),
                )
                .unwrap();
            });
            if started != 0 {
                exiting.recv_timeout(WAIT).unwrap();
                let early = result.recv_timeout(Duration::from_millis(500));
                resume.send(()).unwrap();
                assert!(
                    matches!(early, Err(mpsc::RecvTimeoutError::Timeout)),
                    "worker detached after startup error: {early:?}"
                );
            }
            let error = result.recv_timeout(WAIT).unwrap();
            assert!(
                matches!(error, HostError::Storage(ref e) if e.contains("injected Raft worker")),
                "{error}"
            );
            opener.join().unwrap();
            drop(TcpListener::bind(&listen).unwrap());
            cfg.create = false;
            let host = Host::start(cfg, Arc::new(Machine::default())).unwrap();
            host.shutdown();
            drop(host);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn direct_checkpoint_spawn_failure_releases_the_journal() {
        use crate::{runtime::FAIL_WORKER, LocalHost};
        use std::sync::Arc;
        let root = std::env::temp_dir().join(format!("local-spawn-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut config = LocalConfig {
            group: 81,
            directory: root.join("journal"),
            create: true,
            initial_state: [0; 32],
            sync_writes: true,
        };
        FAIL_WORKER.set(Some((0, None)));
        let error = LocalHost::start(config.clone(), Arc::new(Machine::default()))
            .err()
            .expect("spawn error");
        assert!(matches!(error, HostError::Storage(ref e) if e.contains("injected Raft worker")), "{error}");
        config.create = false;
        let host = LocalHost::start(config, Arc::new(Machine::default())).unwrap();
        assert_eq!(host.status().applied.index, 1);
        host.shutdown();
        drop(host);
        fs::remove_dir_all(root).unwrap();
    }

    fn unbound_live_start(direct: bool) {
        use crate::{Host, JournalBinding, JournalInspection, LocalHost};
        use std::sync::Arc;
        let root = std::env::temp_dir().join(format!("raft-bound-{direct}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut local = LocalConfig {
            group: 81,
            directory: root.join("journal"),
            create: true,
            initial_state: [0; 32],
            sync_writes: true,
        };
        let mut config = local.as_raft();
        if !direct {
            let socket = mako_test_ports::listener();
            config.listen = socket.local_addr().unwrap().to_string();
            config.peers[0].address = config.listen.clone();
            config.namespace = None;
            config.group = 81;
        }
        let placement = JournalPlacement::Local;
        let id = [7; 32];
        // Publish the bound authority and stop before ordering even a no-op.
        let first = crate::Founding::new(&config, &placement, &root, vec![1], None).unwrap();
        let record = crate::Bootstrap::new(&root, &first, &first, &id, true, None);
        let plan = JournalBinding::plan_create(&record, &config.directory, &id, 0).unwrap();
        drop(Opened::start(&config, &placement, Some(plan)).unwrap());
        local.create = false;
        config.create = false;
        let files = || {
            fs::read_dir(local.directory.join("base"))
                .unwrap()
                .map(|f| {
                    let f = f.unwrap();
                    (f.file_name(), f.metadata().unwrap().modified().unwrap())
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let before = files();
        let other = Arc::new(Machine::default());
        let result = if direct {
            LocalHost::start(local.clone(), other.clone()).map(drop)
        } else {
            Host::start(config.clone(), other.clone()).map(|h| h.shutdown())
        };
        let after = files();
        let journal = JournalInspection::replicated(&config, &placement, &id).unwrap();
        let committed = journal.committed_index();
        drop(journal);
        // Offline inspection of the same journal is still allowed.
        let log = Log::open(Mode::Replicated(config)).unwrap();
        assert_eq!(log.committed().index, committed);
        drop(log);
        fs::remove_dir_all(root).unwrap();
        assert!(
            matches!(result, Err(HostError::Corruption(ref reason)) if reason.contains("bound")),
            "{result:?}"
        );
        assert_eq!(before, after, "opened a native writer before refusing");
        assert_eq!(committed, 0);
        assert_eq!(other.applied_position().unwrap(), Position::default());
    }

    #[test]
    fn unbound_live_host_cannot_start_a_bound_journal() {
        unbound_live_start(true);
    }

    #[test]
    fn unbound_replica_cannot_start_a_bound_journal() {
        unbound_live_start(false);
    }

    #[test]
    fn live_plan_is_bound_to_the_complete_record_and_target_driver() {
        use crate::{Bootstrap, Founding, Host, JournalBinding, JournalInspection, LocalHost};
        use std::sync::Arc;
        let root = std::env::temp_dir().join(format!("raft-plan-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut cfg = LocalConfig {
            group: 12,
            directory: root.join("log"),
            create: true,
            initial_state: [0; 32],
            sync_writes: true,
        };
        let placement = JournalPlacement::Local;
        let first =
            Founding::new(&cfg.as_raft(), &placement, &root, b"rows".to_vec(), None).unwrap();
        let id = [3; 32];
        let record = Bootstrap::new(&root, &first, &first, &id, true, None);
        let plan = || JournalBinding::plan_create(&record, &cfg.directory, &id, 0).unwrap();
        assert!(JournalBinding::plan_create(&record, &cfg.directory, &[9; 32], 0).is_err());
        assert!(JournalBinding::plan_create(&record, &cfg.directory, &id, 1).is_err());
        let other = LocalConfig {
            directory: root.join("other"),
            ..cfg.clone()
        };
        assert!(LocalHost::start_bound(
            other,
            Arc::new(Machine::default()),
            &placement,
            Some(plan())
        )
        .is_err());
        assert!(Host::start_bound(
            cfg.as_raft(),
            Arc::new(Machine::default()),
            &placement,
            Some(plan())
        )
        .is_err());
        assert!(!root.join("other").exists() && !cfg.directory.exists());
        let host = LocalHost::start_bound(
            cfg.clone(),
            Arc::new(Machine::default()),
            &placement,
            Some(plan()),
        )
        .unwrap();
        drop(host);
        cfg.create = false;
        let inspect = || JournalInspection::local(&cfg, &placement, &id).unwrap();
        let mut wrong = first.clone();
        wrong.application = b"changed".to_vec();
        let pin = crate::journal_identity(&cfg.directory).unwrap();
        for bad in [
            Bootstrap::new(&root, &first, &wrong, &id, true, None),
            Bootstrap::new(&root, &first, &first, &id, false, None),
            Bootstrap::new(&root, &first, &first, &id, false, Some([5; 32])),
        ] {
            assert!(inspect().plan_open(&bad, &id, 1).is_err());
        }
        let done = Bootstrap::new(&root, &first, &first, &id, false, Some(pin));
        assert!(inspect().plan_open(&done, &id, 2).is_err());
        assert!(inspect().plan_open(&done, &id, 1).is_ok());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_covered_image_checks_membership_now_and_payload_before_every_restore() {
        use crate::LocalHost;
        use std::sync::Arc;

        let root = std::env::temp_dir().join(format!("raft-deferred-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut cfg = LocalConfig {
            group: 86,
            directory: root.join("journal"),
            create: true,
            initial_state: [0; 32],
            sync_writes: true,
        };
        let live = Arc::new(Machine::default());
        let host = LocalHost::start(cfg.clone(), live.clone()).unwrap();
        host.propose(1, vec![b'x'; 256 << 10]).unwrap();
        let cut = host.checkpoint().unwrap();
        let tail = host.propose(1, b"suffix".to_vec()).unwrap().position;
        assert!(tail.index > cut.index);
        drop(host);
        cfg.create = false;
        let image = fs::read_dir(cfg.directory.join("checkpoints"))
            .unwrap().next().unwrap().unwrap().path();
        let members = image.join(snapshot::MEMBERSHIP);
        let good = fs::read(&members).unwrap();
        let mut damaged = good.clone();
        damaged[0] ^= 1;
        fs::write(&members, damaged).unwrap();
        let rejected = |machine| {
            LocalHost::start(cfg.clone(), machine).err().expect("accepted damaged image")
        };
        assert!(matches!(rejected(live.clone()), HostError::Corruption(e)
            if e.contains("RAFT-HOST-MEMBERSHIP corrupt")));
        fs::write(&members, good).unwrap();

        let file = image.join("state");
        let mut state = fs::read(&file).unwrap();
        *state.last_mut().unwrap() ^= 1; // still decodes, with the original position
        fs::write(&file, state).unwrap();
        snapshot::HASHED_BYTES.set(0);
        let host = LocalHost::start(cfg.clone(), live).unwrap();
        assert_eq!(host.status().applied, tail);
        let metadata = members.metadata().unwrap().len() + image.join(snapshot::MANIFEST).metadata().unwrap().len();
        assert_eq!(snapshot::HASHED_BYTES.get() as u64, metadata);
        drop(host);
        let empty = Arc::new(Machine::default());
        let corrupt = |error| {
            assert!(matches!(error, HostError::Corruption(ref e) if e.contains("state corrupt")), "{error:?}");
        };
        corrupt(rejected(empty.clone()));
        let offline = Log::open(Mode::Local(cfg)).unwrap();
        corrupt(offline.verify_checkpoint().unwrap_err());
        corrupt(offline.recover(&*empty).unwrap_err());
        assert_eq!(empty.applied_position().unwrap(), Position::default());
        drop(offline);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn local_and_offline_startup_reuse_the_checked_image_and_retained_entries() {
        use crate::{JournalBinding, JournalInspection, LocalHost};
        use std::sync::Arc;

        let root = std::env::temp_dir().join(format!("raft-checked-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut cfg = LocalConfig {
            group: 81,
            directory: root.join("journal"),
            create: true,
            initial_state: [0; 32],
            sync_writes: true,
        };
        let placement = JournalPlacement::Local;
        let id = [6; 32];
        let first = crate::Founding::new(&cfg.as_raft(), &placement, &root, vec![1], None).unwrap();
        let pending = crate::Bootstrap::new(&root, &first, &first, &id, true, None);
        let writer = LocalHost::start_bound(
            cfg.clone(),
            Arc::new(Machine::default()),
            &placement,
            Some(JournalBinding::plan_create(&pending, &cfg.directory, &id, 0).unwrap()),
        )
        .unwrap();
        writer.propose(1, b"prefix".to_vec()).unwrap();
        let cut = writer.checkpoint().unwrap();
        let tail = writer.propose(1, b"-tail".to_vec()).unwrap().position;
        drop(writer);
        cfg.create = false;

        snapshot::INSPECTIONS.set(0);
        snapshot::VALIDATIONS.set(0);
        let inspected = JournalInspection::local(&cfg, &placement, &id).unwrap();
        assert_eq!(snapshot::INSPECTIONS.get(), 1);
        assert_eq!(snapshot::VALIDATIONS.get(), 0);
        let machine = Arc::new(Machine::default());
        let pin = crate::journal_identity(&cfg.directory).unwrap();
        let record = crate::Bootstrap::new(&root, &first, &first, &id, false, Some(pin));
        let plan = inspected.plan_open(&record, &id, 0).unwrap();
        assert_eq!(snapshot::VALIDATIONS.get(), 1);
        let live = LocalHost::start_bound(
            cfg.clone(),
            machine.clone(),
            &placement,
            Some(plan.into_binding()),
        )
        .unwrap();
        assert_eq!(live.status().applied, tail);
        assert_eq!(machine.0.lock().1, b"prefix-tail");
        assert_eq!(snapshot::VALIDATIONS.get(), 1);
        drop(live);

        snapshot::INSPECTIONS.set(0);
        snapshot::VALIDATIONS.set(0);
        let inspected = JournalInspection::local(&cfg, &placement, &id).unwrap();
        assert_eq!(snapshot::INSPECTIONS.get(), 1);
        assert_eq!(snapshot::VALIDATIONS.get(), 0);
        let (_, entry) = inspected.command(tail.index).unwrap();
        let retained = entry.data().unwrap().as_ptr();
        let log = Log::open_bound(Mode::Local(cfg.clone()), &placement, Some(inspected)).unwrap();
        assert_eq!(log.disk.journal.state.entries[0].1[1..].as_ptr(), retained);
        assert_eq!(log.verify_checkpoint().unwrap(), cut);
        assert_eq!(snapshot::VALIDATIONS.get(), 1);
        let restored = Machine::default();
        assert_eq!(log.recover(&restored).unwrap(), tail);
        assert_eq!(restored.0.lock().1, b"prefix-tail");
        assert_eq!(snapshot::VALIDATIONS.get(), 1);
        drop(log);

        // A raw application checkpoint callback can be reached from *above*
        // the cut when the working head ends in control records alone.
        let plan = JournalInspection::local(&cfg, &placement, &id).unwrap()
            .plan_open(&record, &id, tail.index).unwrap();
        let writer = LocalHost::start_bound(
            cfg.clone(), Arc::new(restored), &placement, Some(plan.into_binding()),
        ).unwrap();
        assert_eq!(writer.checkpoint().unwrap(), tail);
        writer.set_checkpoint_bytes(1 << 20).unwrap();
        let control = writer.status().applied;
        assert_eq!(control.index, tail.index + 1);
        drop(writer);
        let inspected = JournalInspection::local(&cfg, &placement, &id).unwrap();
        let file = inspected.checkpoint().unwrap().1.join("state");
        let mut bytes = fs::read(&file).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(file, bytes).unwrap();
        let receipt = |index| {
            assert_eq!(index, control.index);
            Ok((control.term, inspected.prefix(control)?))
        };
        let called = std::cell::Cell::new(false);
        let error = inspected.verify_applied(control, receipt, |_, _| {
            called.set(true);
            Ok(receipt)
        }, std::convert::identity).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("state corrupt"));
        assert!(!called.get());
        drop(inspected);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bounded_direct_log_recovers_and_converts_a_cold_suffix() {
        use std::sync::Arc;
        const CHILD: &str = "RAFT_HOST_TEST_CACHE_ACCOUNTING";
        if std::env::var_os(CHILD).is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "offline::tests::bounded_direct_log_recovers_and_converts_a_cold_suffix", "--nocapture"])
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let root = std::env::temp_dir().join(format!("raft-cold-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let cfg = LocalConfig {
            group: 85,
            directory: root.join("log"),
            create: true,
            initial_state: [0; 32],
            sync_writes: true,
        };
        crate::set_log_cache_limits(4096, 3).unwrap();
        let live = Arc::new(Machine::default());
        let writer = crate::LocalHost::start(cfg.clone(), live.clone()).unwrap();
        let mut expected = Vec::new();
        for n in 0..128u8 {
            let bytes = vec![n; [512, 640, 768, 3584, 8192][n as usize % 5]];
            expected.extend_from_slice(&bytes);
            let command = writer.propose(1, bytes).unwrap();
            assert_eq!(writer.status().applied, command.position);
            let (charged, count) = crate::cache::occupancy();
            assert!(charged <= 4096 && count <= 3);
            assert_eq!(count, [1, 2, 3, 1, 0][n as usize % 5]);
        }
        let mut usage = writer.status().log;
        assert!(usage.retained_bytes > 80 * 4096);
        assert_eq!(live.0.lock().1, expected);
        writer.shutdown();
        drop(writer);
        assert_eq!(crate::cache::occupancy().1, 0);

        let source = Log::open(Mode::Local(cfg.clone())).unwrap();
        let view = source.disk.journal.view();
        assert!(view.streamed() && view.state.entries.is_empty());
        // A readdress across the hard limit must count the bytes following
        // the crossing entry, even when its offset is no longer in memory.
        let control = crate::history::ENTRY_BYTES;
        usage.hard_limit_bytes = 4096;
        assert!(!source.checked.history.admit_control(view, &usage, control).unwrap());
        usage.hard_limit_bytes = usage.retained_bytes;
        assert!(source.checked.history.admit_control(view, &usage, control).unwrap());
        let recovered = Machine::default();
        let tip = source.recover(&recovered).unwrap();
        assert_eq!(*recovered.0.lock(), *live.0.lock());
        let directory = root.join("converted");
        assert_eq!(source.copy_checkpoint(&directory, &recovered).unwrap(), tip);
        let copy = Log::open(Mode::Local(LocalConfig { directory, ..cfg })).unwrap();
        let restored = Machine::default();
        assert_eq!(copy.recover(&restored).unwrap(), tip);
        assert_eq!(*restored.0.lock(), *live.0.lock());
        drop((source, copy));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn conversion_preserves_raft_vote_term_and_uncommitted_suffix_without_applying_it() {
        let root = std::env::temp_dir().join(format!("raft-offline-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let config = Config {
            group: 900,
            node: 7,
            directory: root.join("source"),
            peers: vec![7, 9, 11]
                .into_iter()
                .map(|id| crate::Peer {
                    id,
                    address: format!("127.0.0.1:{id}"),
                    endpoint: String::new(),
                })
                .collect(),
            ..Default::default()
        };
        let mode = Mode::Replicated(config.clone());
        let mut disk = Opened::open(
            &Config {
                create: true,
                ..config.clone()
            },
            &JournalPlacement::Local,
            None,
        )
        .unwrap()
        .log;
        let hard = Hard {
            term: 4,
            vote: 9,
            commit: 2,
        };
        let tail = (4, encode_command(Some(b"uncommitted")));
        disk.journal
            .persist(Record {
                hard: Some(hard),
                replace_from: Some(1),
                entries: vec![
                    (2, encode_command(None)),
                    (3, encode_command(Some(b"committed"))),
                    tail.clone(),
                ],
                ..Default::default()
            })
            .unwrap();
        disk.journal.flush().unwrap();
        drop(disk);
        let log = Log::open(mode.clone()).unwrap();
        assert!(
            Log::open(mode).is_err(),
            "source lease excludes live conversion"
        );
        let machine = Machine::default();
        let cut = log.recover(&machine).unwrap();
        assert_eq!(cut, Position { index: 2, term: 3 });
        assert_eq!(machine.0.lock().1, b"committed");
        let target = root.join("target");
        log.copy_checkpoint(&target, &machine).unwrap();
        let converted = Log::open(Mode::Replicated(Config {
            directory: target,
            ..config
        }))
        .unwrap();
        assert_eq!(converted.disk.journal.state.hard, hard);
        assert_eq!(converted.disk.journal.state.entries, vec![tail]);
        let restored = Machine::default();
        assert_eq!(converted.recover(&restored).unwrap(), cut);
        assert_eq!(*restored.0.lock(), *machine.0.lock());
        drop(converted);
        drop(log);
        fs::remove_dir_all(root).unwrap();
    }
}
