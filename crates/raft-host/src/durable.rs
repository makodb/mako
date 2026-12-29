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
use std::{io::Read, path::PathBuf, sync::Arc};

/// Immutable creation authority. The local data/journal ID and sync policy
/// share this write batch, but are private to each physical replica.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Header {
    format: String,
    pub group: u64,
    pub node: u16,
    pub initial_state: [u8; 32],
    pub bootstrap: Membership,
    pub namespace: Option<u64>,
}

pub(crate) struct Opened {
    pub log: RocksLog,
    pub checked: crate::inspection::Verified,
}

impl Opened {
    pub fn open(
        cfg: &Config,
        placement: &crate::JournalPlacement,
        binding: Option<crate::JournalBinding>,
    ) -> std::io::Result<Self> {
        let (binding, verified) = crate::JournalBinding::split(binding);
        let mut header = None;
        let log = RocksLog::open_bound(
            &cfg.directory, cfg.create, cfg.sync_writes, placement, binding, |saved| {
                let (id, bytes, resolved) = authority(cfg, saved)?;
                header = Some(resolved);
                Ok((id, bytes))
            },
        )?;
        let header = header.expect("journal has resolved authority");
        let checked = match verified {
            Some(checked) if checked.header == header => checked,
            Some(_) => return Err(crate::inspection::invalid("journal header changed during open")),
            None => crate::inspection::Verified::read(cfg, &log.journal.state, header)?,
        };
        Ok(Self { log, checked })
    }

    pub fn prefix(&self) -> policy::Prefix {
        let state = &self.log.journal.state;
        policy::Prefix {
            term: state.hard.term, vote: state.hard.vote,
            commit: state.hard.commit, last: state.last(),
        }
    }

    /// Save the addresses given to this open before anything listens on them.
    /// The record is a normal committed configuration, so a crash leaves
    /// either the old pair or the new one, and a checkpoint retains it.
    pub fn readdress(&mut self, cfg: &Config) -> Result<(), HostError> {
        let membership = &self.checked.membership;
        let saved = membership.peers().find(|p| p.id == cfg.node);
        let (Some(mut owner), Some(saved)) = (cfg.advertised(), saved) else {
            return Ok(());
        };
        if owner.endpoint.is_empty() {
            owner.endpoint = saved.endpoint.clone();
        }
        if owner == *saved {
            return Ok(());
        }
        let state = &self.log.journal.state;
        let tail = (state.hard.commit - state.snap_index) as usize;
        let pending = state.entries[tail..].iter().any(|(_, bytes)| bytes.first() == Some(&2));
        let next = policy::readdress(
            self.prefix(), cfg.node, membership.voters.len(), membership.is_voter(cfg.node),
            membership.learners.len(), pending, raft_core::RAFT_INDEX_LIMIT - 2,
        ).ok_or_else(|| HostError::Unavailable(format!(
            "server {} is known to its group as {} and {}. A server can change its addresses only \
            while it is alone. In a larger group add a replacement server, then remove this one",
            saved.id, saved.address, saved.endpoint,
        )))?;
        let position = Position { index: next.commit, term: next.term };
        let members = membership.readdress(position.index, owner).map_err(HostError::Unavailable)?;
        membership.successor(&members, position).map_err(HostError::Corruption)?;
        let mut bytes = Vec::new();
        CommandCodec.encode(&Command::Membership(members.clone()), &mut bytes);
        let mut usage = crate::CheckpointStatus::default();
        self.checked.history.update(&mut usage, state.hard.commit);
        if !self.checked.history.control_fits(
            usage.retained_bytes, usage.hard_limit_bytes, crate::history::ENTRY_BYTES - 1 + bytes.len() as u64,
        ) {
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

pub(crate) struct Disk {
    pub history: crate::history::History,
    pub bootstrap: Membership,
    pub sequence: u64,
    pub state: SavedState<Command>,
    pub fs: Arc<dyn StoreFs>,
    pub path: PathBuf,
    log: RocksLog,
}
impl Disk {
    pub(crate) fn replay(&self, checked: &crate::inspection::Verified, machine: &dyn crate::StateMachine)
        -> Result<Position, crate::HostError>
    {
        checked.replay(&self.log.journal.state, machine)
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
        let Opened { log, checked: mut verified } = opened;
        verified.history.extend(&log.journal.state, None).map_err(crate::inspection::invalid)?;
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
                fs,
                path: cfg.directory.clone(),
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
fn new_id() -> Result<u64, String> {
    let mut bytes = [0; 8];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| e.to_string())?;
    let id = u64::from_be_bytes(bytes);
    if id == 0 {
        return Err("reserved Raft group ID, retry creation".into());
    }
    Ok(id)
}

pub(crate) fn authority(
    cfg: &Config,
    saved: Option<&[u8]>,
) -> Result<(Identity, Vec<u8>, Header), String> {
    // This lane changes the required shape. The common format/version bump
    // belongs to integration. There is deliberately no fallback decoder.
    let header: Header = if let Some(saved) = saved {
        crate::wire::decode(saved).map_err(|_| "unsupported journal header format")?
    } else {
        let bootstrap = Membership::bootstrap(cfg.peers.clone())?;
        let group = if cfg.group == 0 {
            if cfg.namespace.is_none() || !bootstrap.original(cfg.node) {
                return Err("only the founding server can allocate the group ID".into());
            }
            new_id()?
        } else {
            cfg.group
        };
        Header {
            format: "raft-host/3".into(),
            group,
            node: cfg.node,
            initial_state: cfg.initial_state,
            bootstrap,
            namespace: cfg.namespace,
        }
    };
    if header.format != "raft-host/3" || header.group == 0 || header.node != cfg.node
        || (cfg.group != 0 && header.group != cfg.group)
        || (cfg.group == 0 && (cfg.namespace.is_none() || cfg.namespace != header.namespace))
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
        || header.namespace.is_some() && !bootstrap.original(cfg.node)
    {
        return Err("invalid bootstrap membership".into());
    }
    let bytes = crate::wire::encode(&header)?;
    let digest = Sha256::digest(&bytes);
    let identity = Identity {
        site: u32::from(cfg.node),
        partition: header.group as u32,
        fingerprint: u64::from_be_bytes(digest[..8].try_into().unwrap()),
        format: 0x524c_0001,
    };
    Ok((identity, bytes, header))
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
        let old = crate::wire::encode(&("raft-host/3", header.group, 1u16, [3u8;32],
            (0u64, vec![(1u16,"127.0.0.1:3131")], Vec::<(u16,String)>::new(), Vec::<u16>::new())))
            .unwrap();
        assert!(authority(&explicit, Some(&old)).is_err());
        let old_local = b"local-log/1\ngroup=0\n";
        assert!(authority(&local, Some(old_local)).is_err());
        explicit.group = if header.group == 1 {2} else {1};
        assert!(authority(&explicit, Some(&bytes)).is_err());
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
            let result = opened.readdress(&cfg);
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
            opened.readdress(&cfg).unwrap();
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
