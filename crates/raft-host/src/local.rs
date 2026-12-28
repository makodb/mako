//! Single-disk ordering over the same RocksDB log used by the Raft driver.
use crate::{AdmissionError, HostError, Position, Proposal, ProposalStatus, StateMachine, Status};
use parking_lot::{Condvar, Mutex, RwLock};
use raft_store::{
    journal::{decode_command, encode_command, RocksLog},
    Hard, Identity, RealFs, Record, SnapRef,
};
use std::{
    path::PathBuf,
    sync::{atomic::AtomicBool, Arc},
    time::Duration,
};

#[derive(Clone, Debug)]
pub struct LocalConfig {
    pub group: u64,
    /// Identity of application data that predates this journal, zero if empty.
    pub initial_state: [u8; 32],
    pub directory: PathBuf,
    pub create: bool,
    pub sync_writes: bool,
}
struct Inner {
    disk: Mutex<RocksLog>,
    status: RwLock<Status>,
    machine: Arc<dyn StateMachine>,
    directory: PathBuf,
    group: u64,
}
#[derive(Clone)]
pub struct LocalHost(Arc<Inner>);
pub(crate) fn open_log(
    config: &LocalConfig,
    placement: &crate::JournalPlacement,
) -> Result<RocksLog, String> {
    open_bound(config, placement, None)
        .map(|(log, _)| log)
        .map_err(|e| e.to_string())
}
pub(crate) fn open_bound(
    config: &LocalConfig,
    placement: &crate::JournalPlacement,
    binding: Option<crate::JournalBinding>,
) -> std::io::Result<(RocksLog, Option<crate::snapshot::Image>)> {
    let (binding, verified) = crate::JournalBinding::split(binding);
    let log = RocksLog::open_bound(
        &config.directory,
        config.create,
        config.sync_writes,
        placement,
        binding,
        |_| Ok(authority(config)),
    )?;
    let checked = match verified {
        Some(checked) => checked,
        None => crate::inspection::Verified::read(
            &config.directory,
            config.group,
            &log.journal.state,
            None,
        )?,
    };
    Ok((log, checked.image))
}
pub(crate) fn authority(config: &LocalConfig) -> (Identity, Vec<u8>) {
    let id = Identity {
        site: 0,
        partition: config.group as u32,
        fingerprint: config.group,
        format: 0x524c_0001,
    };
    let mut authority = format!("local-log/1\ngroup={}\n", config.group);
    if config.initial_state != [0; 32] {
        authority.push_str(&format!("initial_state={:02x?}\n", config.initial_state));
    }
    (id, authority.into_bytes())
}
impl LocalHost {
    pub fn start(config: LocalConfig, machine: Arc<dyn StateMachine>) -> Result<Self, HostError> {
        Self::start_with_placement(config, machine, &crate::JournalPlacement::Local)
    }
    /// Select the journal's file placement independently of working data.
    pub fn start_with_placement(
        config: LocalConfig,
        machine: Arc<dyn StateMachine>,
        placement: &crate::JournalPlacement,
    ) -> Result<Self, HostError> {
        Self::start_bound(config, machine, placement, None)
    }

    pub fn start_bound(
        config: LocalConfig,
        machine: Arc<dyn StateMachine>,
        placement: &crate::JournalPlacement,
        binding: Option<crate::JournalBinding>,
    ) -> Result<Self, HostError> {
        let storage = HostError::Storage;
        let (mut disk, image) = open_bound(&config, placement, binding)?;
        let mut applied = machine.recovery_position()?;
        if disk.journal.sequence == 0 {
            if applied != Position::default() {
                return Err(HostError::Corruption("applied data exists without its local command log; restore data and log together".into()));
            }
            disk.journal
                .persist(Record {
                    hard: Some(Hard {
                        term: 1,
                        vote: u16::MAX,
                        commit: 1,
                    }),
                    replace_from: Some(1),
                    entries: vec![(1, encode_command(None))],
                    ..Record::default()
                })
                .map_err(storage)?;
        }
        let state = &disk.journal.state;
        let mut retained_generation = None;
        if let Some(image) = image {
            let expected = image.reference.position;
            retained_generation = Some(image.reference.generation.clone());
            if applied.index <= expected.index {
                machine.restore_checkpoint(&image.directory, expected)?;
                applied = machine.recovery_position()?;
                if applied != expected {
                    return Err(HostError::Corruption(
                        "local checkpoint publication mismatch".into(),
                    ));
                }
            }
        } else if state.snap_index != 0 {
            return Err(HostError::Corruption(
                "local snapshot has no application checkpoint".into(),
            ));
        }
        if state.hard.term != 1
            || state.hard.commit != state.last()
            || applied.index < state.snap_index
            || applied.index > state.hard.commit
            || (applied.index == 0 && applied.term != 0)
            || (applied.index > 0 && applied.term != 1)
        {
            return Err(HostError::Corruption(
                "local applied prefix disagrees with committed authority".into(),
            ));
        }
        for index in applied.index + 1..=state.hard.commit {
            let position = Position { index, term: 1 };
            let command = decode_command(&state.entries[(index - state.snap_index - 1) as usize].1)
                .map_err(HostError::Corruption)?;
            machine.apply_ordered(position, crate::OrderedEntry::local(command))?;
            if machine.recovery_position()? != position {
                return Err(HostError::Corruption(
                    "local application did not advance its prefix".into(),
                ));
            }
            applied = position;
        }
        machine
            .verify_recovered(applied)
            .map_err(HostError::Corruption)?;
        collect_artifacts(
            &config.directory,
            state.image.as_deref(),
            retained_generation.as_deref(),
        )
        .map_err(storage)?;
        let status = Status {
            membership: Default::default(),
            term: 1,
            leader: Some(0),
            is_leader: true,
            committed: applied,
            applied,
            checkpoint: Position {
                index: state.snap_index,
                term: state.snap_term,
            },
            applied_bytes_since_checkpoint: state
                .entries
                .iter()
                .map(|(_, bytes)| bytes.len().saturating_sub(1) as u64) // exclude command tag
                .fold(0, u64::saturating_add),
            durable_sequence: disk.journal.sequence,
            failure: None,
        };
        Ok(Self(Arc::new(Inner {
            disk: Mutex::new(disk),
            status: RwLock::new(status),
            machine,
            directory: config.directory,
            group: config.group,
        })))
    }
    pub fn status(&self) -> Status {
        self.0.status.read().clone()
    }
    /// Publish a complete application checkpoint before discarding log entries.
    /// The same checked image/reference format is used by the Raft host. An I/O
    /// error leaves authority uncertain and fences this host until recovery.
    pub fn checkpoint(&self) -> Result<Position, HostError> {
        let mut disk = self.0.disk.lock();
        let status = self.status();
        if status.failure.is_some() || !status.is_leader {
            return Err(HostError::Unavailable(
                "local checkpoint unavailable".into(),
            ));
        }
        if disk.journal.state.snap_index == status.applied.index {
            return Ok(status.applied);
        }
        let result: Result<Position, String> = (|| {
            let image = crate::snapshot::create(
                &self.0.directory,
                self.0.group,
                status.applied,
                &*self.0.machine,
                true, // A compacted prefix must have durable checkpoint files.
                None,
            )?;
            self.0
                .machine
                .validate_checkpoint(&image.directory, status.applied)?;
            if !raft_core::retention::may_trim(
                status.applied.index,
                image.reference.position.index,
                true,
                true,
            ) {
                return Err("checkpoint does not cover local log prefix".into());
            }
            let fs = RealFs::with_sync_writes(true);
            let name = raft_store::images::write(
                &fs,
                &self.0.directory.join("images"),
                status.applied.index,
                status.applied.term,
                &crate::wire::encode(&image.reference)?,
            )
            .map_err(|e| e.to_string())?;
            disk.journal.persist(Record {
                snapshot: Some(SnapRef {
                    index: status.applied.index,
                    term: status.applied.term,
                    image: Some(name.clone()),
                    keep: true,
                }),
                ..Record::default()
            })?;
            disk.journal.flush()?;
            // Local logs have no outgoing snapshot streams. Only after the
            // new reference is durable may older or unpublished files go away.
            collect_artifacts(
                &self.0.directory,
                Some(&name),
                Some(&image.reference.generation),
            )?;
            Ok(status.applied)
        })();
        match result {
            Ok(position) => {
                let mut status = self.0.status.write();
                status.checkpoint = position;
                status.applied_bytes_since_checkpoint = 0;
                status.durable_sequence = disk.journal.sequence;
                Ok(position)
            }
            Err(error) => {
                self.0.status.write().failure = Some(error.clone());
                Err(HostError::Storage(error))
            }
        }
    }
    pub fn read_barrier(
        &self,
        expected_term: u64,
        _timeout: Duration,
    ) -> Result<Position, HostError> {
        let _gate = self.0.disk.lock();
        let status = self.status();
        if status.failure.is_some() || !status.is_leader {
            return Err(HostError::Unavailable("local log unavailable".into()));
        }
        if expected_term != status.term {
            return Err(HostError::NotLeader);
        }
        Ok(status.applied)
    }
    pub fn propose(&self, expected_term: u64, bytes: Vec<u8>) -> Result<Proposal, AdmissionError> {
        if bytes.len() > crate::MAX_COMMAND_BYTES {
            return Err(AdmissionError::TooLarge);
        }
        let mut disk = self.0.disk.lock();
        let status = self.status();
        if let Some(failure) = status.failure {
            return Err(AdmissionError::Unavailable(failure));
        }
        if !status.is_leader || expected_term != 1 {
            return Err(AdmissionError::NotLeader {
                term: 1,
                leader: None,
            });
        }
        let index = disk
            .journal
            .state
            .last()
            .checked_add(1)
            .ok_or_else(|| AdmissionError::Unavailable("local log exhausted".into()))?;
        let position = Position { index, term: 1 };
        if let Err(error) = disk.journal.persist(Record {
            hard: Some(Hard {
                term: 1,
                vote: u16::MAX,
                commit: index,
            }),
            replace_from: Some(index),
            entries: vec![(1, encode_command(Some(&bytes)))],
            ..Record::default()
        }) {
            self.0.status.write().failure = Some(error);
            return Err(AdmissionError::Unknown);
        }
        let proposal = Proposal {
            position,
            completion: Arc::new((Mutex::new(ProposalStatus::Committed), Condvar::new())),
            committed: Arc::new(AtomicBool::new(true)),
        };
        {
            let mut status = self.0.status.write();
            status.committed = position;
            status.durable_sequence = disk.journal.sequence;
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.0.machine.apply(position, Some(&bytes)).and_then(|()| {
                if self.0.machine.applied_position()? == position {
                    Ok(())
                } else {
                    Err("local application did not advance its prefix".into())
                }
            })
        }))
        .unwrap_or_else(|_| Err("local application panicked after durable commitment".into()));
        match result {
            Ok(()) => {
                let mut status = self.0.status.write();
                status.applied = position;
                status.applied_bytes_since_checkpoint = status
                    .applied_bytes_since_checkpoint
                    .saturating_add(bytes.len() as u64);
                proposal.set(ProposalStatus::Applied);
            }
            Err(error) => {
                self.0.status.write().failure = Some(error.clone());
                proposal.set(ProposalStatus::StorageFailed(error));
            }
        }
        Ok(proposal)
    }
    pub fn shutdown(&self) {
        let _gate = self.0.disk.lock();
        let mut status = self.0.status.write();
        status.is_leader = false;
        status.failure.get_or_insert("local log closed".into());
    }
}

// Called under the exclusive local-log directory lock, after authoritative
// recovery or checkpoint publication. Raft has separate image leases and must
// not use this collector while outgoing transfers can still own an old image.
fn collect_artifacts(
    root: &std::path::Path,
    image: Option<&str>,
    generation: Option<&str>,
) -> Result<(), String> {
    fn generation_name(name: &str) -> bool {
        let mut parts = name.split('-');
        if !parts
            .next()
            .is_some_and(|part| part.parse::<u64>().is_ok_and(|n| n > 0))
            || !parts
                .next()
                .is_some_and(|part| part.parse::<u64>().is_ok_and(|n| n > 0))
        {
            return false;
        }
        match parts.next() {
            None => true, // Older deterministic generation name.
            Some(nonce) => {
                !nonce.is_empty()
                    && nonce.len() <= 32
                    && nonce.bytes().all(|b| b.is_ascii_hexdigit())
                    && parts.next().is_none()
            }
        }
    }
    for (subdir, retained, directory) in
        [("checkpoints", generation, true), ("images", image, false)]
    {
        let path = root.join(subdir);
        let entries = match std::fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && retained.is_none() => {
                continue
            }
            Err(error) => return Err(error.to_string()),
        };
        let mut removed = false;
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if retained == Some(name) {
                continue;
            }
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if directory && kind.is_dir() && generation_name(name) {
                std::fs::remove_dir_all(entry.path()).map_err(|e| e.to_string())?;
                removed = true;
            } else if !directory
                && kind.is_file()
                && raft_store::images::parse_name(name.strip_suffix(".tmp").unwrap_or(name))
                    .is_some()
            {
                std::fs::remove_file(entry.path()).map_err(|e| e.to_string())?;
                removed = true;
            }
        }
        if removed {
            std::fs::File::open(path)
                .and_then(|dir| dir.sync_all())
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
