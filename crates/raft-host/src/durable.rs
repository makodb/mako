use crate::{
    wire::{Command, CommandCodec},
    Config, Membership, Position,
};
use raft_core::{CoreOutput, RaftCore};
use raft_store::{
    journal::RocksLog, Codec, Hard, Identity, RealFs, Record, SavedState, SnapRef, StoreFs,
};
use std::{path::PathBuf, sync::Arc};

pub(crate) struct Disk {
    pub bootstrap: Membership,
    pub sequence: u64,
    pub state: SavedState<Command>,
    pub fs: Arc<dyn StoreFs>,
    pub path: PathBuf,
    log: RocksLog,
}
impl Disk {
    pub(crate) fn into_log(self) -> RocksLog {
        self.log
    }
    #[cfg(test)]
    fn open(cfg: &Config) -> Result<Self, String> {
        Self::open_with_placement(cfg, &crate::JournalPlacement::Local)
    }
    pub fn open_with_placement(
        cfg: &Config,
        placement: &crate::JournalPlacement,
    ) -> Result<Self, String> {
        Self::open_bound(cfg, placement, None)
            .map(|(disk, _)| disk)
            .map_err(|e| e.to_string())
    }
    pub(crate) fn open_bound(
        cfg: &Config,
        placement: &crate::JournalPlacement,
        binding: Option<crate::JournalBinding>,
    ) -> std::io::Result<(Self, crate::inspection::Verified)> {
        let (binding, verified) = crate::JournalBinding::split(binding);
        let fs: Arc<dyn StoreFs> = Arc::new(RealFs::with_sync_writes(cfg.sync_writes));
        let mut bootstrap = Membership::default();
        let log = RocksLog::open_bound(
            &cfg.directory,
            cfg.create,
            cfg.sync_writes,
            placement,
            binding,
            |saved| {
                let (id, bytes, members) = authority(cfg, saved)?;
                bootstrap = members;
                Ok((id, bytes))
            },
        )?;
        let raw = &log.journal.state;
        let verified = match verified {
            Some(checked) => checked,
            None => crate::inspection::Verified::read(
                &cfg.directory,
                cfg.group,
                raw,
                Some(bootstrap.clone()),
            )?,
        };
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
        image: Option<String>,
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
        if let Some(s) = note.snap_ {
            record.snapshot = Some(SnapRef {
                index: s.index_,
                term: s.term_ as u64,
                image: Some(image.ok_or("snapshot lacks durable manifest reference")?),
                keep: s.keep_,
            });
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
    pub fn checkpoint_base(&mut self) -> Result<(), String> {
        self.log.journal.flush()
    }
}
pub(crate) fn authority(
    cfg: &Config,
    saved: Option<&[u8]>,
) -> Result<(Identity, Vec<u8>, Membership), String> {
    // Bootstrap and authority are in the same atomic RocksDB creation
    // batch. Reopening ignores seeds, never identity or durability.
    type Authority = (String, u64, u16, [u8; 32], Membership);
    let bootstrap = if let Some(saved) = saved {
        let (format, group, node, initial, members): Authority = crate::wire::decode(saved)?;
        if format != "raft-host/3"
            || group != cfg.group
            || node != cfg.node
            || initial != cfg.initial_state
        {
            return Err("Raft host identity mismatch".into());
        }
        members
    } else {
        Membership::bootstrap(cfg.peers.clone())?
    };
    bootstrap.validate()?;
    if bootstrap.index != 0 || !bootstrap.learners.is_empty() || !bootstrap.removed.is_empty() {
        return Err("invalid bootstrap membership".into());
    }
    let mut original = cfg.clone();
    original.peers = bootstrap.voters.clone();
    let identity = Identity {
        site: cfg.node as u32,
        partition: cfg.group as u32,
        fingerprint: fingerprint(&original),
        format: 0x524c_0001,
    };
    let authority: Authority = (
        "raft-host/3".into(),
        cfg.group,
        cfg.node,
        cfg.initial_state,
        bootstrap.clone(),
    );
    Ok((identity, crate::wire::encode(&authority)?, bootstrap))
}

fn fingerprint(cfg: &Config) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for byte in cfg
        .group
        .to_le_bytes()
        .into_iter()
        .chain(cfg.peers.iter().flat_map(|p| p.id.to_le_bytes()))
    {
        h = (h ^ byte as u64).wrapping_mul(0x100000001b3);
    }
    if cfg.initial_state != [0; 32] {
        for byte in cfg.initial_state {
            h = (h ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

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
