use crate::{
    membership_core as policy,
    wire::{Command, CommandCodec},
    Config, HostError, Membership, Position,
};
use raft_core::{CoreOutput, RaftCore};
use raft_store::{
    journal::RocksLog, Codec, Hard, Identity, RealFs, Record, SavedState, SnapRef, StoreFs,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

// Also version the intent that precedes the first journal batch.
pub(crate) const AUTHORITY_FORMAT: &str = "raft-host/4";

/// Immutable creation authority. The local data/journal ID and sync policy
/// share this write batch, but are private to each physical replica.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Header {
    format: String,
    pub group: u64,
    pub node: u16,
    pub initial_state: [u8; 32],
    pub bootstrap: Membership,
    founder: Option<Founder>,
}

/// An original startup setting can be used again on the same directory.
/// It is never a group ID for replication, snapshots or joining servers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Founder {
    label: u64,
    namespace: Option<u64>,
}

impl Founder {
    fn setting(cfg: &Config) -> Self {
        Self {
            label: cfg.group,
            namespace: cfg.namespace,
        }
    }
}

pub(crate) struct Opened {
    pub log: RocksLog,
    pub checked: crate::inspection::Verified,
}

impl Opened {
    // Only live startup retires the private allocation. By now the journal
    // rename and its parent directories are durable under the same lease.
    pub fn start(
        cfg: &Config,
        placement: &crate::JournalPlacement,
        binding: Option<crate::JournalBinding>,
    ) -> io::Result<Self> {
        let opened = Self::open(cfg, placement, binding)?;
        if opened.log.journal.sequence == 0 && opened.checked.header.founder.is_some() {
            let path = allocation_path(&cfg.directory.canonicalize()?)?;
            if path.try_exists()? {
                fs::remove_file(&path)?;
                crate::runtime::crash_point(cfg, "bootstrap.allocation-removed");
            }
            sync_parent(&path)?;
        }
        Ok(opened)
    }

    pub fn open(
        cfg: &Config,
        placement: &crate::JournalPlacement,
        binding: Option<crate::JournalBinding>,
    ) -> std::io::Result<Self> {
        let (binding, verified, allocated) = crate::JournalBinding::split(binding);
        Self::load(cfg, placement, binding, verified, allocated, false)
    }

    pub(crate) fn offline(
        cfg: &Config,
        placement: &crate::JournalPlacement,
        inspection: Option<crate::JournalInspection>,
    ) -> io::Result<Self> {
        let (binding, verified) = inspection.map(crate::JournalInspection::into_parts).unzip();
        Self::load(cfg, placement, binding, verified, None, true)
    }

    fn load(
        cfg: &Config,
        placement: &crate::JournalPlacement,
        binding: Option<raft_store::journal::Binding>,
        verified: Option<crate::inspection::Verified>,
        mut allocated: Option<NewGroup>,
        offline: bool,
    ) -> io::Result<Self> {
        let database = binding.as_ref().filter(|_| verified.is_none()).map(|b| b.database().to_owned());
        let mut header = None;
        let mut allocation_error = None;
        let resolve_authority = |saved: Option<&[u8]>| {
            // This callback holds the journal lease. A shared catalog
            // already recorded its allocation in GROUP.creating.
            if saved.is_none() {
                allocated = NewGroup::reserve(cfg, database.as_deref(), allocated.take()).map_err(
                    |error| {
                        let why = error.to_string();
                        allocation_error = Some(error);
                        why
                    },
                )?;
            }
            let (id, bytes, resolved) = resolve(cfg, saved, allocated.take())?;
            header = Some(resolved);
            Ok((id, bytes))
        };
        let log = if offline && binding.is_none() {
            RocksLog::open_offline(
                &cfg.directory,
                cfg.sync_writes,
                placement,
                cfg.group == 0 && cfg.namespace.is_some(),
                resolve_authority,
            )
        } else if cfg.group == 0 && cfg.namespace.is_some() {
            RocksLog::open_direct(
                &cfg.directory, cfg.create, cfg.sync_writes, placement, binding, resolve_authority,
            )
        } else {
            RocksLog::open_bound(
                &cfg.directory,
                cfg.create,
                cfg.sync_writes,
                placement,
                binding,
                resolve_authority,
            )
        }
        .map_err(|error| allocation_error.unwrap_or(error))?;
        let header = header.expect("journal has resolved authority");
        if log.journal.sequence == 0 && verified.is_none() {
            NewGroup::pending(cfg, database.as_deref(), Some(&header))?;
        }
        let checked = match verified {
            Some(checked) if checked.header == header => checked,
            Some(_) => return Err(crate::inspection::invalid("journal header changed during open")),
            None => crate::inspection::Verified::read(cfg, log.journal.view(), header)?,
        };
        Ok(Self { log, checked })
    }

    pub fn prefix(&self) -> policy::Prefix {
        let state = &self.log.journal.state;
        policy::Prefix {
            term: state.hard.term, vote: state.hard.vote,
            commit: state.hard.commit, last: self.log.journal.view().last(),
        }
    }

    /// Save the addresses given to this open before anything listens on them.
    /// The record is a normal committed configuration, so a crash leaves
    /// either the old pair or the new one, and a checkpoint retains it.
    pub fn readdress(
        &mut self,
        cfg: &Config,
        machine: &dyn crate::StateMachine,
    ) -> Result<(), HostError> {
        let membership = &self.checked.membership;
        let Some((saved, owner)) = membership.address_change(cfg) else {
            return Ok(());
        };
        let state = &self.log.journal.state;
        let view = self.log.journal.view();
        let mut pending = false;
        for row in view.entries(state.hard.commit, view.last())? {
            pending |= row?.command().first() == Some(&2);
        }
        let next = policy::readdress(
            self.prefix(), cfg.node, membership.voters.len(), membership.is_voter(cfg.node),
            membership.learners.len(), pending, raft_core::RAFT_INDEX_LIMIT - 2,
        ).ok_or_else(|| HostError::Unavailable(format!(
            "server {} is known to its group as {} and {}. A server can change its addresses only \
            while it is alone. In a larger group add a replacement server, then remove this one",
            saved.id, saved.address, saved.endpoint,
        )))?;
        // The move commits the retained tail and one new entry. Compare
        // the application with the original commit before saving either.
        self.checked.check_position(view, machine)?;
        let position = Position { index: next.commit, term: next.term };
        let members = membership.readdress(position.index, owner).map_err(HostError::Unavailable)?;
        membership.successor(&members, position).map_err(HostError::Corruption)?;
        let mut bytes = Vec::new();
        CommandCodec.encode(&Command::Membership(members.clone()), &mut bytes);
        let mut usage = crate::CheckpointStatus::default();
        self.checked.history.update(&mut usage, state.hard.commit);
        if !self.checked.history.admit_control(
            view, &usage, crate::history::ENTRY_BYTES - 1 + bytes.len() as u64,
        )? {
            return Err(HostError::Unavailable(
                "log limit reached, reopen at the saved address to finish checkpointing".into()
            ));
        }
        crate::runtime::crash_point(cfg, "readdress.before-save");
        self.log.journal.persist(Record {
            hard: Some(Hard { term: next.term, vote: next.vote, commit: next.commit }),
            replace_from: Some(next.last),
            entries: vec![(next.term, bytes)],
            ..Record::default()
        }).map_err(HostError::Storage)?;
        crate::runtime::crash_point(cfg, "readdress.saved");
        self.checked.membership = members;
        Ok(())
    }
}

// Checkpoint workers can write an unselected reference without access to
// the journal. Only Disk::persist can select it and trim the prefix.
#[derive(Clone)]
pub(crate) struct ImageStore {
    pub fs: Arc<dyn StoreFs>,
    path: PathBuf,
}
impl ImageStore {
    pub fn save_image(&self, position: Position, reference: &[u8]) -> Result<String, String> {
        raft_store::images::write(
            &*self.fs,
            &self.path.join("images"),
            position.index,
            position.term,
            reference,
        )
        .map_err(|error| error.to_string())
    }
}

pub(crate) struct Disk {
    pub history: crate::history::History,
    pub bootstrap: Membership,
    pub sequence: u64,
    pub state: SavedState<Command>,
    pub images: ImageStore,
    log: RocksLog,
}
impl Disk {
    pub(crate) fn replay(&self, checked: &crate::inspection::Verified, machine: &dyn crate::StateMachine)
        -> Result<Position, crate::HostError>
    {
        checked.replay(self.log.journal.view(), &self.history, machine)
    }
    #[cfg(test)]
    fn open(cfg: &Config) -> Result<Self, String> {
        Self::open_with_placement(cfg, &crate::JournalPlacement::Local)
    }
    #[cfg(test)]
    pub fn open_with_placement(
        cfg: &Config,
        placement: &crate::JournalPlacement,
    ) -> Result<Self, String> {
        Self::open_bound(cfg, placement, None)
            .map(|(disk, _)| disk)
            .map_err(|e| e.to_string())
    }
    #[cfg(test)]
    pub(crate) fn open_bound(
        cfg: &Config,
        placement: &crate::JournalPlacement,
        binding: Option<crate::JournalBinding>,
    ) -> std::io::Result<(Self, crate::inspection::Verified)> {
        let opened = Opened::open(cfg, placement, binding)?;
        Self::from_open(cfg, opened)
    }

    pub(crate) fn from_open(
        cfg: &Config,
        opened: Opened,
    ) -> std::io::Result<(Self, crate::inspection::Verified)> {
        let Opened { mut log, checked: mut verified } = opened;
        log.journal.materialize(Vec::new())?;
        verified.history.for_raft(&log.journal.state).map_err(crate::inspection::invalid)?;
        // Image references are recovery authority even with async proposals.
        let fs: Arc<dyn StoreFs> = Arc::new(RealFs::with_sync_writes(true));
        let bootstrap = verified.header.bootstrap.clone();
        let raw = &log.journal.state;
        let mut state = SavedState::new(u16::MAX);
        state.hard = raw.hard;
        state.snap_index = raw.snap_index;
        state.snap_term = raw.snap_term;
        state.image = raw.image.clone();
        for (term, bytes) in &raw.entries {
            state.entries.push((
                *term,
                CommandCodec
                    .decode(bytes)
                    .map_err(crate::inspection::invalid)?,
            ));
        }
        Ok((
            Self {
                history: std::mem::take(&mut verified.history),
                bootstrap,
                sequence: log.journal.sequence,
                state,
                images: ImageStore { fs, path: cfg.directory.clone() },
                log,
            },
            verified,
        ))
    }
    pub fn persist(
        &mut self,
        core: &RaftCore<Command>,
        output: &mut CoreOutput,
        image: Option<(String, crate::snapshot::Manifest)>,
    ) -> Result<(), String> {
        let Some(note) = output.take_persist() else {
            return Ok(());
        };
        let mut record = Record::default();
        if note.hard_ {
            record.hard = Some(Hard {
                term: note.term_,
                vote: note.vote_,
                commit: note.commit_,
            });
        }
        let mut cut = None;
        if let Some(s) = note.snap_ {
            let (name, manifest) = image.ok_or("snapshot lacks durable manifest reference")?;
            let at = Position { index: s.index_, term: s.term_ as u64 };
            if at != manifest.position || s.keep_ && self.history.seal(s.index_)? != manifest.seal {
                return Err("checkpoint cumulative prefix mismatch".into());
            }
            record.snapshot = Some(SnapRef {
                index: at.index,
                term: at.term,
                image: Some(name.clone()),
                keep: s.keep_,
            });
            cut = Some((at, manifest, name, s.keep_));
        }
        if note.log_from_ != 0 {
            record.replace_from = Some(note.log_from_);
            for i in note.log_from_..=core.raft_log_.last_index() {
                let entry = core
                    .raft_log_
                    .get(i)
                    .ok_or("missing log entry in persistence note")?;
                record
                    .entries
                    .push((entry.term() as u64, entry.cmd().clone()));
            }
        }
        let mut bytes = Vec::new();
        raft_store::record::encode(&record, &CommandCodec, &mut bytes);
        let raw = raft_store::record::decode(&bytes, &raft_store::BytesCodec)?;
        self.log.journal.persist(raw)?;
        if let Some((at, manifest, name, keep)) = cut {
            crate::runtime::confirm_checkpoint(&mut self.log.journal, at, &manifest, &name)?;
            self.history.compact(at.index, manifest.seal, keep)?;
        }
        self.history.extend(&self.log.journal.state, record.replace_from)?;
        self.sequence = self.log.journal.sequence;
        self.state.apply(record)?;
        Ok(())
    }
    pub fn cumulative_fingerprint(&self, at: Position) -> Option<[u8; 32]> {
        if crate::inspection::term(&self.log.journal.state, at.index) != Some(at.term) {
            return None;
        }
        self.history.seal(at.index).ok().map(|s| s.fingerprint)
    }

    /// Refuse a conflicting committed cut, or keeping a suffix whose
    /// matching term conceals a different prefix. A different-term
    /// uncommitted suffix can still be replaced. For an older compacted
    /// position only Covered is possible, with our own newer witness.
    pub fn check_snapshot(&self, at: Position, fingerprint: Option<[u8; 32]>) -> Result<(), String> {
        let local = self.cumulative_fingerprint(at);
        let state = &self.log.journal.state;
        if fingerprint.is_none() || at.index >= state.snap_index
            && (state.hard.commit >= at.index || local.is_some())
            && local != fingerprint
        {
            return Err("Raft cumulative snapshot fingerprint mismatch".into());
        }
        Ok(())
    }

    /// Compare before entering the core. Its normal backtracking handles
    /// missing entries and different terms. At equal terms it would skip
    /// an overlapping entry without ever comparing the command bytes.
    /// Return false when the whole RPC is below our compacted boundary.
    pub fn check_append(&self, previous: &mut Position, fingerprint: Option<[u8; 32]>,
                        batch: &mut crate::wire::Batch) -> Result<bool, String> {
        let mismatch = "Raft cumulative prefix fingerprint mismatch";
        let mut digest = fingerprint.ok_or(mismatch)?;
        if previous.index == 0 && (previous.term != 0 || digest != [0; 32]) {
            return Err(mismatch.into());
        }
        let skip = self.state.snap_index.saturating_sub(previous.index);
        if skip > batch.0.len() as u64 {
            return Ok(false);
        }
        // An RPC straddling our cut supplies its own starting digest.
        // Reconstruct through the common cut, then pass the suffix alone.
        for (term, command) in batch.0.drain(..skip as usize) {
            previous.index += 1;
            previous.term = term;
            digest = command.ordered(&mut Vec::new())?.fingerprint(*previous, digest);
        }
        let Some(expected) = self.cumulative_fingerprint(*previous) else {
            if skip != 0 { return Err(mismatch.into()); }
            return Ok(true);
        };
        if expected != digest {
            return Err(mismatch.into());
        }
        for (offset, (term, command)) in batch.0.iter().enumerate() {
            let at = Position { index: previous.index + offset as u64 + 1, term: *term };
            let Some(expected) = self.cumulative_fingerprint(at) else { break };
            digest = command.ordered(&mut Vec::new())?.fingerprint(at, digest);
            if expected != digest {
                return Err(mismatch.into());
            }
        }
        Ok(true)
    }
    pub fn enroll(&mut self, p: Position, digest: [u8; 32], key: [u8; 32]) -> Result<(), HostError> {
        if p.index == 0 || p.index > self.state.hard.commit || self.cumulative_fingerprint(p) != Some(digest) {
            return Err(HostError::Unavailable("recovery floor changed during enrollment".into()));
        }
        self.log.journal.enroll(key).map_err(HostError::Storage)
    }
}
// A failed creation operation is not a read of required evidence.
fn allocation_io(error: io::Error) -> io::Error {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::InvalidInput => {
            io::Error::other(format!("founder allocation: {error}"))
        }
        _ => error,
    }
}

pub(crate) fn allocation_path(journal: &Path) -> io::Result<PathBuf> {
    let name = journal.file_name().ok_or_else(|| crate::inspection::invalid("missing journal name"))?;
    Ok(journal.with_file_name(format!(".{}.allocating", name.to_string_lossy())))
}

fn sync_parent(path: &Path) -> io::Result<()> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    fs::File::open(parent)?.sync_all()
}

/// A shared database catalog needs the group ID before it can compute its
/// initial state. Allocate once and consume the allocation at journal creation.
pub struct NewGroup {
    id: u64,
    journal: Option<PathBuf>,
}

impl NewGroup {
    fn record(
        id: u64,
        setting: &Founder,
        cfg: &Config,
        database: Option<&[u8]>,
    ) -> io::Result<Vec<u8>> {
        let mut bytes = id.to_be_bytes().to_vec();
        bytes.extend(Sha256::digest(crate::wire::encode(&(
            id, setting, cfg.node, cfg.initial_state, cfg.sync_writes, database,
        )).map_err(crate::inspection::invalid)?));
        Ok(bytes)
    }

    // Before rename the setting comes from the opener. Afterwards it must
    // match the immutable header, including when reopened by actual group ID.
    pub(crate) fn pending(
        cfg: &Config,
        database: Option<&[u8]>,
        selected: Option<&Header>,
    ) -> io::Result<Option<Self>> {
        use crate::inspection::invalid;
        let path = match selected {
            Some(_) => allocation_path(&cfg.directory.canonicalize()?)?,
            None => allocation_path(&cfg.directory)?,
        };
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
            Ok(m) if !m.is_file() || m.len() != 40 => {
                return Err(invalid("invalid pending founder allocation"));
            }
            Ok(_) => {}
        }
        let mut bytes = [0; 40];
        fs::File::open(&path)?.read_exact(&mut bytes)?;
        let id = u64::from_be_bytes(bytes[..8].try_into().unwrap());
        let founder = cfg.peers.len() == 1 && cfg.peers[0].id == cfg.node;
        let mismatch = || invalid("pending founder allocation has a different group or role");
        if !crate::bootstrap_core::allocation_owner(id, selected.map(|h| h.group), founder) {
            return Err(mismatch());
        }
        let setting = match selected {
            Some(header) => header.founder.clone().ok_or_else(mismatch)?,
            None => Founder::setting(cfg),
        };
        if id == 0 || Self::record(id, &setting, cfg, database)? != bytes {
            return Err(invalid("pending founder allocation does not match this bootstrap"));
        }
        Ok(Some(Self { id, journal: Some(cfg.directory.clone()) }))
    }

    // The native stage is disposable up to the log rename. Keep the
    // founder ID outside it, pinned to this bootstrap and data binding.
    // The first published address pair is owned by the journal header.
    fn reserve(
        cfg: &Config,
        database: Option<&[u8]>,
        expected: Option<Self>,
    ) -> io::Result<Option<Self>> {
        let group = if let Some(saved) = Self::pending(cfg, database, None)? {
            if expected.is_some_and(|group| group.id != saved.id) {
                return Err(crate::inspection::invalid(
                    "pending founder allocation differs from creation record",
                ));
            }
            saved
        } else {
            let membership = Membership::bootstrap(cfg.peers.clone()).map_err(crate::inspection::invalid)?;
            if !membership.original(cfg.node) {
                return Ok(None);
            }
            let path = allocation_path(&cfg.directory)?;
            let temp = path.with_extension("allocating.next");
            if temp.try_exists().map_err(allocation_io)? {
                fs::remove_file(&temp).map_err(allocation_io)?;
            }
            let group = match expected {
                Some(group) => group,
                None => Self::allocate()?,
            };
            let mut file = fs::File::create_new(&temp).map_err(allocation_io)?;
            file.write_all(&Self::record(
                group.id,
                &Founder::setting(cfg),
                cfg,
                database,
            )?)
            .map_err(allocation_io)?;
            file.sync_all().map_err(allocation_io)?;
            crate::runtime::crash_point(cfg, "bootstrap.allocation-file");
            fs::rename(&temp, &path).map_err(allocation_io)?;
            crate::runtime::crash_point(cfg, "bootstrap.allocation-renamed");
            group
        };
        // The log parent may itself have just been created.
        for parent in std::path::absolute(&cfg.directory)
            .map_err(allocation_io)?
            .ancestors()
            .skip(1)
        {
            fs::File::open(parent)
                .map_err(allocation_io)?
                .sync_all()
                .map_err(allocation_io)?;
        }
        crate::runtime::crash_point(cfg, "bootstrap.allocated");
        Ok(Some(group))
    }

    pub(crate) fn recorded(id: u64, directory: &Path) -> Self {
        Self {
            id,
            journal: Some(directory.to_owned()),
        }
    }

    pub fn allocate() -> std::io::Result<Self> {
        let mut random = std::fs::File::open("/dev/urandom").map_err(allocation_io)?;
        loop {
            let mut bytes = [0; 8];
            random.read_exact(&mut bytes).map_err(allocation_io)?;
            let id = u64::from_be_bytes(bytes);
            if id != 0 {
                return Ok(Self { id, journal: None });
            }
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    /// The shared catalog owner has verified the intent under the root
    /// lease. Its allocation can only finish that same journal.
    pub fn from_intent(root: &std::path::Path) -> std::io::Result<Self> {
        let mut bytes = [0; 8];
        std::fs::File::open(root.join("GROUP.creating"))?.read_exact(&mut bytes)?;
        let id = u64::from_be_bytes(bytes);
        if id == 0 {
            return Err(crate::inspection::invalid("missing pending group ID"));
        }
        Ok(Self { id, journal: Some(root.join("log")) })
    }
}

pub(crate) fn authority(
    cfg: &Config,
    saved: Option<&[u8]>,
) -> Result<(Identity, Vec<u8>, Header), String> {
    resolve(cfg, saved, None)
}

fn resolve(
    cfg: &Config,
    saved: Option<&[u8]>,
    allocated: Option<NewGroup>,
) -> Result<(Identity, Vec<u8>, Header), String> {
    let header: Header = if let Some(saved) = saved {
        if allocated.is_some() {
            return Err("cannot assign a new group to an existing journal".into());
        }
        crate::wire::decode(saved).map_err(|_| "unsupported journal header format")?
    } else {
        let bootstrap = Membership::bootstrap(cfg.peers.clone())?;
        let (group, founder) = if bootstrap.original(cfg.node) {
            let id = match allocated {
                Some(group) => group,
                None => NewGroup::allocate().map_err(|e| e.to_string())?,
            };
            if id.journal.as_ref().is_some_and(|path| *path != cfg.directory) {
                return Err("pending group belongs to a different journal".into());
            }
            (id.id(), Some(Founder::setting(cfg)))
        } else {
            if cfg.group == 0 || cfg.namespace.is_some() || allocated.is_some() {
                return Err("a learner or initial quorum needs an assigned Raft group ID".into());
            }
            (cfg.group, None)
        };
        Header {
            format: AUTHORITY_FORMAT.into(),
            group,
            node: cfg.node,
            initial_state: cfg.initial_state,
            bootstrap,
            founder,
        }
    };
    if header.format != AUTHORITY_FORMAT {
        return Err("unsupported journal header format".into());
    }
    if header.group == 0 || header.node != cfg.node
        || (header.group != cfg.group && header.founder != Some(Founder::setting(cfg)))
        || (header.bootstrap.is_voter(cfg.node) && header.initial_state != cfg.initial_state)
    {
        return Err("Raft journal authority mismatch (group, server or initial state)".into());
    }
    let bootstrap = &header.bootstrap;
    bootstrap.validate()?;
    if !bootstrap.is_voter(header.node) && header.initial_state != [0; 32] {
        return Err("new learner must start empty".into());
    }
    if bootstrap.index != 0 || !bootstrap.learners.is_empty() || !bootstrap.removed.is_empty()
        || header.founder.is_some() != bootstrap.original(cfg.node)
    {
        return Err("invalid bootstrap membership".into());
    }
    let (identity, bytes) = header.authority()?;
    Ok((identity, bytes, header))
}

impl Header {
    pub(crate) fn original_config(&self, mut cfg: Config) -> Config {
        cfg.peers = self.bootstrap.voters.clone();
        if let Some(founder) = &self.founder {
            cfg.group = founder.label;
            cfg.namespace = founder.namespace;
        }
        cfg
    }

    pub(crate) fn direct_founder(&self) -> bool {
        self.founder.as_ref().is_some_and(|f| f.namespace.is_some())
    }

    pub(crate) fn authority(&self) -> Result<(Identity, Vec<u8>), String> {
        let bytes = crate::wire::encode(self)?;
        let digest = Sha256::digest(&bytes);
        let identity = Identity {
            site: u32::from(self.node),
            partition: self.group as u32,
            fingerprint: u64::from_be_bytes(digest[..8].try_into().unwrap()),
            format: 0x524c_0001,
        };
        Ok((identity, bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_last_entry_cannot_hide_a_fork_from_append() {
        use crate::wire::Batch;
        let root = std::env::temp_dir().join(format!(
            "raft-host-fork-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let cfg = crate::LocalConfig {
            directory: root.clone(), group: 93, initial_state: [0; 32], create: true, sync_writes: true,
        }.as_raft();
        let batch = |first: u8| Batch(vec![
            (1, Command::Data(Arc::from([first]))), (1, Command::Data(Arc::from(*b"same"))),
            (2, Command::Noop),
        ]);
        let pos = |index| Position { index, term: if index == 3 { 2 } else { 1 } };
        let mut disk = Disk::open(&cfg).unwrap();
        let saved = &mut disk.log.journal;
        saved.persist(Record {
            hard: Some(Hard { term: 2, vote: 1, commit: 3 }),
            replace_from: Some(1),
            entries: vec![(1, vec![1, b'a']), (1, b"\x01same".to_vec()), (2, vec![0])],
            ..Record::default()
        }).unwrap();
        disk.history.extend(&saved.state, None).unwrap();
        let digest = |first| {
            let mut acc = [0u8; 32];
            for (i, (_, command)) in batch(first).0.iter().take(2).enumerate() {
                acc = command.ordered(&mut Vec::new()).unwrap().fingerprint(pos(i as u64 + 1), acc);
            }
            acc
        };
        let good = digest(b'a');
        let bad = digest(b'b');
        assert_ne!(good, bad);
        let check = |disk: &Disk| {
            assert!(disk.check_snapshot(pos(2), None).is_err());
            assert!(disk.check_snapshot(pos(2), Some(bad)).is_err());
            assert!(disk.check_snapshot(pos(2), Some(good)).is_ok());
            assert!(disk.check_snapshot(Position { index: 2, term: 2 }, Some(good)).is_err());
            assert!(disk.check_append(&mut pos(2), None, &mut Batch(vec![])).is_err());
            assert!(disk.check_append(&mut pos(2), Some(bad), &mut Batch(vec![])).is_err());
            assert!(disk.check_append(&mut pos(2), Some(good), &mut Batch(vec![])).unwrap());
            let zero = Position { index: 0, term: 0 };
            assert!(disk.check_append(&mut Position::default(), Some([0; 32]), &mut batch(b'b')).is_err());
            let mut incoming = batch(b'a');
            let mut previous = zero;
            assert!(disk.check_append(&mut previous, Some([0; 32]), &mut incoming).unwrap());
            assert_eq!(previous.index, disk.state.snap_index);
            assert_eq!(incoming.0.len() as u64, 3 - previous.index);
        };
        check(&disk);
        let seal = disk.history.seal(2).unwrap();
        let snap = SnapRef { index: 2, term: 1, image: Some("test".into()), keep: true };
        disk.log.journal.persist(Record { snapshot: Some(snap), ..Record::default() }).unwrap();
        disk.state.snap_index = 2;
        disk.history.compact(2, seal, true).unwrap();
        check(&disk);
        let mut old = Batch(vec![(1, Command::Noop)]);
        assert!(!disk.check_append(&mut Position::default(), Some([0; 32]), &mut old).unwrap());
        drop(disk);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn private_allocation_path_failure_is_storage() {
        let cfg = crate::LocalConfig {
            directory: std::env::temp_dir()
                .join(format!("absent-allocation-parent-{}", std::process::id()))
                .join("log"),
            group: 0,
            initial_state: [0; 32],
            create: true,
            sync_writes: true,
        }
        .as_raft();
        let err = NewGroup::reserve(&cfg, Some(&[1; 32]), None).err().unwrap();
        let err = HostError::from(err);
        assert!(matches!(err, HostError::Storage(_)), "{err}");
    }

    #[test]
    fn header_is_shared_by_both_drivers_and_rejects_old_authorities() {
        let local = crate::LocalConfig {
            directory: "unused".into(), group: 0, initial_state: [3; 32],
            create: true, sync_writes: true,
        }.as_raft();
        let (_, bytes, header) = authority(&local, None).unwrap();
        assert_ne!(header.group, 0);
        assert!(header.bootstrap.original(1));
        let mut explicit = local.clone();
        explicit.group = header.group;
        explicit.namespace = None;
        let (_, reopened, same) = authority(&explicit, Some(&bytes)).unwrap();
        assert_eq!((reopened, same), (bytes.clone(), header.clone()));
        let mut retired = header.clone();
        retired.format = "raft-host/3".into();
        let retired = crate::wire::encode(&retired).unwrap();
        assert_eq!(authority(&explicit, Some(&retired)).unwrap_err(), "unsupported journal header format");
        let old = crate::wire::encode(&("raft-host/3", header.group, 1u16, [3u8;32],
            (0u64, vec![(1u16,"127.0.0.1:3131")], Vec::<(u16,String)>::new(), Vec::<u16>::new())))
            .unwrap();
        assert!(authority(&explicit, Some(&old)).is_err());
        let old_local = b"local-log/1\ngroup=0\n";
        assert!(authority(&local, Some(old_local)).is_err());
        explicit.group = if header.group == 1 {2} else {1};
        assert!(authority(&explicit, Some(&bytes)).is_err());
        explicit.namespace = local.namespace;
        assert!(authority(&explicit, Some(&bytes)).is_err());
        let mut other_shard = local.clone();
        other_shard.namespace = Some(1);
        assert!(authority(&other_shard, Some(&bytes)).is_err());
    }

    #[test]
    fn a_new_address_commits_the_tail_unless_it_holds_a_membership_change() {
        let root = std::env::temp_dir().join(format!(
            "raft-host-readdress-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let peer = |id: u16, port: u16| crate::Peer {
            id, address: format!("127.0.0.1:{port}"), endpoint: String::new(),
        };
        for membership_in_tail in [false, true] {
            let mut cfg = Config {
                group: 78, node: 1, peers: vec![peer(1, 11)], create: true,
                directory: root.join(membership_in_tail.to_string()), ..Config::default()
            };
            let mut opened = Opened::open(&cfg, &crate::JournalPlacement::Local, None).unwrap();
            let mut entries = vec![(3, vec![0]), (3, b"\x01written".to_vec())];
            if membership_in_tail {
                let next = opened.checked.membership
                    .change(3, &crate::MembershipChange::AddLearner(peer(2, 12))).unwrap();
                let mut bytes = Vec::new();
                CommandCodec.encode(&Command::Membership(next), &mut bytes);
                entries.push((3, bytes));
            }
            let last = entries.len() as u64;
            opened.log.journal.persist(Record {
                hard: Some(Hard { term: 4, vote: 2, commit: 1 }),
                replace_from: Some(1), entries, ..Record::default()
            }).unwrap();
            drop(opened);
            cfg.create = false;
            cfg.peers = vec![peer(1, 13)];
            let mut opened = Opened::open(&cfg, &crate::JournalPlacement::Local, None).unwrap();
            let before = opened.log.journal.sequence;
            if !membership_in_tail {
                // Even an application matching the retained command exactly
                // has applied too much if that command was never committed.
                use crate::StateMachine;
                let ahead = crate::offline::tests::Machine::default();
                ahead.apply(Position { index: 1, term: 3 }, None).unwrap();
                ahead
                    .apply(Position { index: 2, term: 3 }, Some(b"written"))
                    .unwrap();
                assert!(matches!(
                    opened.readdress(&cfg, &ahead),
                    Err(HostError::Corruption(_))
                ));
                assert_eq!(opened.log.journal.sequence, before);
                assert_eq!(opened.checked.membership.voters, [peer(1, 11)]);
            }
            let machine = crate::offline::tests::Machine::default();
            let result = opened.readdress(&cfg, &machine);
            if membership_in_tail {
                assert!(matches!(&result, Err(HostError::Unavailable(e)) if e.contains("127.0.0.1:11")), "{result:?}");
                assert_eq!(opened.log.journal.sequence, before);
                assert_eq!(opened.checked.membership.voters, [peer(1, 11)]);
                continue;
            }
            result.unwrap();
            // The vote of term 4 belongs to another server and stays binding.
            let hard = opened.log.journal.state.hard;
            assert_eq!((hard.term, hard.vote, hard.commit, opened.log.journal.state.last()), (5, 1, last + 1, last + 1));
            opened.readdress(&cfg, &machine).unwrap();
            assert_eq!(opened.log.journal.sequence, before + 1);
            drop(opened);
            cfg.peers = vec![peer(9, 19)];
            let opened = Opened::open(&cfg, &crate::JournalPlacement::Local, None).unwrap();
            assert_eq!(opened.checked.membership.voters, [peer(1, 13)]);
            assert_eq!(opened.checked.membership.index, last + 1);
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn persistent_store_refuses_durability_mode_changes() {
        let root = std::env::temp_dir().join(format!(
            "raft-host-policy-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        for sync_writes in [true, false] {
            let mut cfg = Config {
                group: 77,
                node: 1,
                peers: vec![crate::Peer {
                    id: 1,
                    address: "127.0.0.1:1".into(),
                    endpoint: String::new(),
                }],
                directory: root.join(if sync_writes { "sync" } else { "async" }),
                create: true,
                sync_writes,
                ..Config::default()
            };
            drop(Disk::open(&cfg).unwrap());
            cfg.create = false;
            drop(Disk::open(&cfg).unwrap());
            cfg.sync_writes = !sync_writes;
            assert!(
                Disk::open(&cfg).is_err(),
                "a store was silently opened under a different durability policy"
            );
            cfg.sync_writes = sync_writes;
            drop(Disk::open(&cfg).unwrap());
            cfg.peers.push(crate::Peer {
                id: 2,
                address: "127.0.0.1:2".into(),
                endpoint: String::new(),
            });
            assert_eq!(Disk::open(&cfg).unwrap().bootstrap.voters.len(), 1);
            cfg.initial_state = [7; 32];
            assert!(
                Disk::open(&cfg).is_err(),
                "initial application identity changed on reopen"
            );
            cfg.directory = root.join(if sync_writes {
                "seeded-sync"
            } else {
                "seeded-async"
            });
            cfg.create = true;
            drop(Disk::open(&cfg).unwrap());
            cfg.initial_state = [8; 32];
            assert!(
                Disk::open(&cfg).is_err(),
                "different adopted contents reused a journal"
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
