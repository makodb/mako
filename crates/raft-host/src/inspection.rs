//! Evidence for an application that already owns durable data. Keep the
//! catalog and seed checks identical to normal host recovery while inspecting
//! the committed prefix before opening either native database for writing.
use crate::{
    durable, membership_core::{self, Recovery}, snapshot, Config, HostError, JournalPlacement, StateMachine, LocalConfig, Membership, Position,
};
use raft_store::{
    journal::{Binding, Inspection},
    RealFs, SavedState,
};
use std::{io, path::Path};

/// The validated checkpoint and committed membership never outlive or
/// travel separately from the journal lease that authenticated them.
pub struct JournalBinding {
    storage: Binding,
    checked: Option<Verified>,
}

impl JournalBinding {
    pub fn fresh(database: Vec<u8>) -> Self {
        Self {
            storage: Binding::fresh(database),
            checked: None,
        }
    }

    pub fn database(&self) -> &[u8] {
        self.storage.database()
    }

    pub(crate) fn split(binding: Option<Self>) -> (Option<Binding>, Option<Verified>) {
        match binding {
            Some(binding) => (Some(binding.storage), binding.checked),
            None => (None, None),
        }
    }
}

pub struct JournalInspection {
    reader: Inspection,
    verified: Verified,
}

pub(crate) struct Verified {
    // Disk takes ownership of history before Raft startup calls replay.
    // Keep the verified image boundary alongside the startup origin.
    replay_fingerprint: [u8; 32],
    pub history: crate::history::History,
    pub image: Option<snapshot::Image>,
    pub header: durable::Header,
    pub membership: Membership,
    pub origin: [u8; 32],
    pub recovery: Recovery,
}

pub(crate) fn invalid(reason: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.to_string())
}

impl JournalInspection {
    pub fn local(
        config: &LocalConfig,
        placement: &JournalPlacement,
        database: &[u8],
    ) -> io::Result<Self> {
        Self::replicated(&config.as_raft(), placement, database)
    }

    pub fn replicated(
        config: &Config,
        placement: &JournalPlacement,
        database: &[u8],
    ) -> io::Result<Self> {
        let mut header = None;
        let reader = Inspection::open(&config.directory, config.sync_writes, placement, |saved| {
            let (id, bytes, resolved) = durable::authority(config, Some(saved))?;
            header = Some(resolved);
            Ok((id, bytes))
        })?;
        if reader.database() != database {
            return Err(invalid(
                "journal database ID mismatch: foreign journal authority",
            ));
        }
        if config.create && reader.sequence() != 0 {
            return Err(invalid(
                "log already contains records; reopen without create",
            ));
        }
        let verified = Verified::read(config, reader.state(), header.expect("resolved journal"))?;
        verified.membership.check_open(config.node)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        Ok(Self { reader, verified })
    }

    pub fn initial_state(&self) -> [u8; 32] {
        self.verified.origin
    }

    pub fn committed_index(&self) -> u64 {
        self.reader.state().hard.commit
    }
    pub fn enrolled(&self, descriptor: [u8; 32]) -> io::Result<bool> {
        self.reader.enrolled(descriptor)
    }

    pub fn checkpoint(&self) -> Option<(Position, &Path)> {
        self.verified
            .image
            .as_ref()
            .map(|image| (image.reference.position, image.directory.as_path()))
    }
    pub fn replacing(&self, member: u64, at: Position, digest: [u8; 32]) -> bool {
        self.verified.image.as_ref().is_some_and(|image| {
            image.reference.replaced.contains(&crate::install_key(member, at, digest))
        })
    }

    /// The retained journal is folded forward from the authenticated cut
    /// independently of the data. Check the cumulative head and the receipts
    /// of trailing controls back to the last application command or the cut.
    pub fn verify_applied<E, R>(
        &self,
        applied: Position,
        receipt: impl Fn(u64) -> Result<(u64, [u8; 32]), E>,
        checkpoint: impl FnOnce(Position, &Path) -> Result<R, E>,
        error: impl Fn(io::Error) -> E,
    ) -> Result<(), E>
    where
        R: Fn(u64) -> Result<(u64, [u8; 32]), E>,
    {
        if !membership_core::may_replay(self.verified.recovery, applied.index, self.committed_index()) {
            let reason = if applied.index > self.committed_index() {
                "journal behind the applied data"
            } else {
                "nonempty learner has wrong journal origin"
            };
            return Err(error(invalid(reason)));
        }
        let compare = |index, term, digest| {
            if index == applied.index && applied.term != term || receipt(index)? != (term, digest) {
                return Err(error(invalid(format!(
                    "journal history mismatch at position {index}"
                ))));
            }
            Ok(())
        };
        let cut = self.checkpoint().map_or(0, |(p, _)| p.index);
        for index in (cut + 1..=applied.index).rev() {
            let (p, entry) = self.command(index).map_err(&error)?;
            compare(index, p.term, self.prefix(p).map_err(&error)?)?;
            if entry.data().is_some() {
                return Ok(());
            }
        }
        if let Some((p, path)) = self.checkpoint() {
            let image = checkpoint(p, path)?;
            // Even an empty or older receiver must authenticate the image
            // it is about to select, in addition to checking the overlap.
            let boundary = image(cut)?;
            if boundary != (p.term, self.prefix(p).map_err(&error)?) {
                return Err(error(invalid("journal history mismatch at checkpoint boundary")));
            }
            let index = applied.index.min(cut);
            if index != 0 {
                let (term, digest) = if index == cut { boundary } else { image(index)? };
                compare(index, term, digest)?;
            }
        }
        if applied.index == 0 {
            compare(0, 0, [0; 32])?;
        }
        Ok(())
    }

    pub fn prefix(&self, p: Position) -> io::Result<[u8; 32]> {
        if term(self.reader.state(), p.index) != Some(p.term) {
            return Err(invalid("journal history mismatch at prefix term"));
        }
        Ok(self.verified.history.seal(p.index).map_err(invalid)?.fingerprint)
    }

    pub fn command(&self, index: u64) -> io::Result<(Position, crate::OrderedEntry<'_>)> {
        let (term, command) = self.reader.entry(index)?;
        let entry = crate::OrderedEntry::decode(command)
            .map_err(invalid)?;
        Ok((Position { index, term }, entry))
    }

    /// Transfer the validated retained range and its lease to host startup.
    pub fn into_binding(self) -> JournalBinding {
        JournalBinding {
            storage: self.reader.into_binding(),
            checked: Some(self.verified),
        }
    }
}

impl Verified {
    /// A fresh or unbound host has no preflight result. Existing databases
    /// transfer this value from inspection through the same locked open.
    pub(crate) fn read(
        cfg: &Config,
        state: &SavedState<Vec<u8>>,
        header: durable::Header,
    ) -> io::Result<Self> {
        let joining = !header.bootstrap.is_voter(header.node);
        let mut origin = header.initial_state;
        let mut membership = header.bootstrap.clone();
        let mut seal = crate::history::Seal::default();
        let image = if let Some(name) = &state.image {
            let position = Position {
                index: state.snap_index,
                term: state.snap_term,
            };
            let (image, manifest) = snapshot::Image::from_journal(
                &RealFs::with_sync_writes(true),
                &cfg.directory,
                header.group,
                position,
                name,
            )?;
            if origin != manifest.initial_state && (!joining || origin != [0; 32]) {
                return Err(invalid("checkpoint initial state differs from journal authority"));
            }
            origin = manifest.initial_state;
            seal = manifest.seal;
            membership = image.read_membership(&manifest)?;
            if membership.index == 0 && membership != header.bootstrap {
                return Err(invalid("checkpoint bootstrap disagreement"));
            }
            if joining && !membership.peers().any(|peer| peer.id == header.node)
                && !membership.removed.contains(&header.node)
            {
                return Err(invalid("learner absent from installed checkpoint"));
            }
            Some(image)
        } else if state.snap_index != 0 {
            return Err(invalid("missing journal checkpoint"));
        } else {
            None
        };
        let recovery = membership_core::recover_origin(
            joining,
            image.is_some(),
            cfg.initial_state == [0; 32],
            state.last() == 0 && state.hard.commit == 0 && state.hard.vote == u16::MAX,
            cfg.initial_state == origin,
        );
        if recovery == Recovery::Refuse {
            return Err(invalid("empty learner requires snapshot or journal origin differs"));
        }
        // The same bounds, command tags and membership history apply to both
        // drivers. Uncommitted configurations do not confer voting rights.
        let mut prior = state.snap_term;
        if (state.snap_index == 0) != (state.snap_term == 0)
            || state.hard.term >= raft_core::RAFT_INDEX_LIMIT
            || state.last() >= raft_core::RAFT_INDEX_LIMIT - 1
            || state.hard.term == 0 && state.hard.vote != u16::MAX
        {
            return Err(invalid("invalid Raft hard state or snapshot boundary"));
        }
        for (offset, (term, bytes)) in state.entries.iter().enumerate() {
            if *term == 0 || *term < prior {
                return Err(invalid("journal entry terms must be positive and monotone"));
            }
            prior = *term;
            if let Some((&2, payload)) = bytes.split_first() {
                let next: Membership = crate::wire::decode(payload).map_err(invalid)?;
                let index = state.snap_index + offset as u64 + 1;
                if index <= state.hard.commit {
                    membership.successor(&next, Position { index, term: *term }).map_err(invalid)?;
                    membership = next;
                }
            }
        }
        let history = crate::history::History::recover(state, seal).map_err(invalid)?;
        Ok(Self { image, header, membership, origin, recovery, history,
            replay_fingerprint: seal.fingerprint })
    }
}

pub(crate) fn term(state: &SavedState<Vec<u8>>, index: u64) -> Option<u64> {
    if index == state.snap_index {
        return Some(state.snap_term);
    }
    index.checked_sub(state.snap_index + 1)
        .and_then(|i| state.entries.get(i as usize))
        .map(|entry| entry.0)
}

impl Verified {
    /// The direct writer, Raft and offline restoration consume exactly the
    /// same authenticated checkpoint, tagged bytes and committed suffix.
    pub(crate) fn replay(&self, state: &SavedState<Vec<u8>>, machine: &dyn StateMachine)
        -> Result<Position, HostError>
    {
        let mut applied = machine.recovery_position()?;
        if !membership_core::may_replay(self.recovery, applied.index, state.hard.commit)
            || applied.index == 0 && applied.term != 0
        {
            return Err(HostError::Corruption("application exceeds committed authority or lacks its origin".into()));
        }
        if let Some(image) = &self.image {
            let expected = image.reference.position;
            if applied.index <= expected.index {
                machine.validate_origin(&image.directory, expected, self.origin, self.replay_fingerprint)
                    .map_err(HostError::Corruption)?;
                machine.restore_checkpoint(&image.directory, expected)?;
                applied = machine.recovery_position()?;
                if applied != expected {
                    return Err(HostError::Corruption("checkpoint publication mismatch".into()));
                }
            }
            machine.checkpoint_committed(&image.directory, expected).map_err(HostError::Storage)?;
        }
        if term(state, applied.index) != Some(applied.term) {
            return Err(HostError::Corruption("application prefix differs from journal authority".into()));
        }
        for index in applied.index + 1..=state.hard.commit {
            let (term, bytes) = &state.entries[(index - state.snap_index - 1) as usize];
            let position = Position { index, term: *term };
            let entry = crate::OrderedEntry::decode(bytes).map_err(HostError::Corruption)?;
            machine.apply_ordered(position, entry)?;
            if machine.recovery_position()? != position {
                return Err(HostError::Corruption("application replay did not advance exactly".into()));
            }
            applied = position;
        }
        machine.verify_recovered(applied).map_err(HostError::Corruption)?;
        Ok(applied)
    }
}
