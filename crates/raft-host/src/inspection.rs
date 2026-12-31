//! Evidence for an application that already owns durable data. Keep the
//! catalog and seed checks identical to normal host recovery while inspecting
//! the committed prefix before opening either native database for writing.
use crate::{
    bootstrap_core::{Journal, Step},
    durable,
    membership_core::{self, Recovery},
    snapshot, Bootstrap, Config, Founding, HostError, JournalPlacement, LocalConfig, Membership,
    Position, StateMachine,
};
use raft_store::{
    journal::{Binding, Inspection},
    RealFs, SavedState,
};
use std::{
    io,
    path::{Path, PathBuf},
};

/// The checked checkpoint reference and committed membership never outlive or
/// travel separately from the journal lease that authenticated them.
///
/// An ID alone cannot authorize a live writer.
/// ```compile_fail
/// let _ = raft_host::JournalBinding::fresh(vec![1; 32]);
/// ```
pub struct JournalBinding {
    storage: Binding,
    checked: Option<Verified>,
    allocated: Option<crate::NewGroup>,
    pub(crate) step: Step,
    request: Founding,
    root: PathBuf,
}

impl JournalBinding {
    /// A live writer can create a journal only for selected, marked,
    /// unapplied data with the same recorded settings.
    pub fn plan_create(
        bootstrap: &Bootstrap,
        directory: &Path,
        data: &[u8],
        applied: u64,
    ) -> io::Result<Self> {
        bootstrap.require_new_journal(data, applied)?;
        Ok(Self {
            storage: Binding::fresh(data.to_vec()),
            checked: None,
            allocated: bootstrap.saved.allocation(directory),
            step: Step::CreateJournal,
            request: bootstrap.request.clone(),
            root: bootstrap.root.clone(),
        })
    }

    pub(crate) fn check_start(
        &self,
        cfg: &Config,
        placement: &JournalPlacement,
        direct: bool,
    ) -> io::Result<()> {
        let target = Founding::new(
            cfg,
            placement,
            &self.root,
            self.request.application.clone(),
            Some(self.request.group),
        )?;
        if self.request != target
            || direct != self.request.direct()
            || cfg.create != self.creating()
        {
            return Err(invalid(
                "journal startup plan does not match host configuration",
            ));
        }
        Ok(())
    }

    pub fn database(&self) -> &[u8] {
        self.storage.database()
    }

    /// A checked lease is always reopened, never created (even at sequence 0).
    pub fn creating(&self) -> bool {
        self.step == Step::CreateJournal
    }

    pub(crate) fn split(
        binding: Option<Self>,
    ) -> (Option<Binding>, Option<Verified>, Option<crate::NewGroup>) {
        match binding {
            Some(binding) => (Some(binding.storage), binding.checked, binding.allocated),
            None => (None, None, None),
        }
    }
}

/// An inspection alone has no live-start authority.
/// ```compile_fail
/// fn skip(inspection: raft_host::JournalInspection) -> raft_host::JournalBinding {
///     inspection.into_binding()
/// }
/// ```
/// ```compile_fail
/// fn ignore_error(inspection: raft_host::JournalInspection, bootstrap: &raft_host::Bootstrap)
///     -> raft_host::JournalBinding {
///     let _ = inspection.plan_open(bootstrap, &[1; 32], 42);
///     inspection.into_binding()
/// }
/// ```
pub struct JournalInspection {
    reader: Inspection,
    verified: Verified,
    same_voters: bool,
    native: [u8; 32],
    requested_create: bool,
}

/// Only a successful decision can produce this value. The live and offline
/// consumers both take the same retained entries, checkpoint and lease.
pub struct PlannedJournal {
    inspection: JournalInspection,
    step: Step,
    request: Founding,
    root: PathBuf,
}

impl std::ops::Deref for PlannedJournal {
    type Target = JournalInspection;
    fn deref(&self) -> &Self::Target {
        &self.inspection
    }
}

impl PlannedJournal {
    /// Check for an address change under the journal lease, before a
    /// managed server opens its application and journal for writing.
    pub fn moves_singleton(&self, config: &Config) -> bool {
        let members = &self.verified.membership;
        members.voters.len() == 1
            && members.learners.is_empty()
            && members.address_change(config).is_some()
    }

    /// Reconstruct a stopped application's committed state for enrollment
    /// without opening either existing store for writing. Only an ordinary
    /// paired reopen with a covering checkpoint may take this path.
    pub fn recover_private(&self, machine: &dyn StateMachine) -> Result<Position, HostError> {
        if self.step != Step::Open
            || self.checkpoint().is_none()
            || machine.recovery_position()? != Position::default()
        {
            return Err(HostError::Corruption(
                "enrollment requires a complete pair and an empty private application".into(),
            ));
        }
        self.verified
            .replay(self.reader.state(), &self.verified.history, machine)
    }

    pub fn into_inspection(self) -> JournalInspection {
        self.inspection
    }

    pub fn into_binding(self) -> JournalBinding {
        let (storage, verified) = self.inspection.into_parts();
        JournalBinding {
            storage,
            checked: Some(verified),
            allocated: None,
            step: self.step,
            request: self.request,
            root: self.root,
        }
    }
}

pub(crate) struct Verified {
    pub history: crate::history::History,
    pub image: Option<snapshot::Image>,
    // A paired working store proved it already owns the immutable rows at
    // this exact cut. Never use that fact for an install or a later cut.
    materialized_tip: Option<Position>,
    pub header: durable::Header,
    pub membership: Membership,
    pub origin: [u8; 32],
    pub recovery: Recovery,
}

pub(crate) fn invalid(reason: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.to_string())
}

impl JournalInspection {
    /// Reservation follows data selection. Before that point even a valid
    /// reservation belongs to another creation. Never retire it here.
    pub fn require_no_allocation(directory: &Path) -> io::Result<()> {
        match std::fs::symlink_metadata(durable::allocation_path(directory)?) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
            Ok(_) => Err(invalid("pending founder allocation before data selection")),
        }
    }

    /// Read-only check before reopening marked data without a selected
    /// journal. Creation repeats it under the journal lease.
    pub fn check_allocation(config: &Config, bootstrap: &Bootstrap) -> io::Result<()> {
        if durable::NewGroup::pending(config, Some(&bootstrap.database), None)?
            .is_some_and(|allocation| allocation.id() != bootstrap.saved.group)
        {
            return Err(invalid(
                "pending founder allocation differs from creation record",
            ));
        }
        Ok(())
    }

    pub fn check_local_allocation(config: &LocalConfig, bootstrap: &Bootstrap) -> io::Result<()> {
        Self::check_allocation(&config.as_raft(), bootstrap)
    }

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
        let mut normalized = config.clone();
        // Offline rebuild can inspect an existing journal without any voter
        // seeds. No supplied directory is used or persisted in that case.
        if normalized.create || !normalized.peers.is_empty() {
            normalized.normalize_addresses().map_err(invalid)?;
        }
        let config = &normalized;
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
        let header = header.expect("resolved journal");
        // Seed addresses can change while a founder is alone. The founding
        // voter IDs and a joining server's role cannot change mid-creation.
        let voters = &header.bootstrap.voters;
        let same_voters = voters.len() == config.peers.len()
            && voters.iter().all(|v| {
                config
                    .peers
                    .iter()
                    .any(|p| p == v || (voters.len() == 1 && v.id == config.node && p.id == v.id))
            });
        if reader.sequence() == 0 && !same_voters {
            return Err(invalid("empty journal has a different founding authority"));
        }
        let verified = Verified::read(config, reader.state(), header)?;
        if reader.sequence() == 0 {
            durable::NewGroup::pending(config, Some(database), Some(&verified.header))?;
        }
        verified.membership.check_open(config.node)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        Ok(Self {
            reader,
            verified,
            same_voters,
            native: crate::journal_identity(&config.directory)?,
            requested_create: config.create,
        })
    }

    /// Admit a paired application under both leases. Count the entire retained
    /// range. Looking only at commit would allow an uncommitted suffix through.
    pub fn plan_open(
        self,
        bootstrap: &Bootstrap,
        data: &[u8],
        applied: u64,
    ) -> io::Result<PlannedJournal> {
        let header = &self.verified.header;
        let marker = bootstrap.pending;
        let direct = bootstrap.request.direct();
        if ((marker || self.verified.membership.index == 0) && !self.same_voters)
            || (marker && direct != header.direct_founder())
        {
            return Err(invalid(
                "interrupted bootstrap has a different founding authority",
            ));
        }
        let state = self.reader.state();
        let first = state.entries.first();
        let journal = Journal {
            group: header.group,
            native: &self.native,
            membership: self.verified.membership.index,
            id: self.reader.database(),
            sequence: self.reader.sequence(),
            snapshot: state.snap_index != 0 || state.image.is_some(),
            entries: state.entries.len(),
            term: state.hard.term,
            vote: state.hard.vote,
            node: header.node,
            commit: state.hard.commit,
            first_term: first.map_or(0, |e| e.0),
            first_noop: first.is_some_and(|e| e.1.as_slice() == [0]),
        };
        let step = bootstrap.decide(self.requested_create, Some(data), applied, Some(journal))?;
        match step {
            Step::AppendFirst | Step::ApplyFirst | Step::Finish | Step::Open => {
                // A restore must fail before either store opens for writing.
                if applied <= state.snap_index && state.image.is_some()
                    && self.verified.materialized_tip.map(|p| p.index) != Some(applied)
                {
                    self.verify_checkpoint()?;
                }
                Ok(PlannedJournal {
                    inspection: self,
                    step,
                    request: bootstrap.request.clone(),
                    root: bootstrap.root.clone(),
                })
            }
            Step::Refuse if bootstrap.saved.group != header.group => {
                Err(invalid("creation record and journal group ID mismatch"))
            }
            Step::Refuse if bootstrap.pin.is_some_and(|pin| pin != self.native) => {
                Err(invalid("database journal identity mismatch"))
            }
            Step::Refuse if applied > state.hard.commit => {
                Err(invalid("journal behind the applied data"))
            }
            Step::Refuse if self.requested_create && !marker => Err(invalid(
                "database and journal already exist; reopen without create",
            )),
            _ => Err(invalid(
                "journal does not match the database bootstrap state",
            )),
        }
    }

    pub fn initial_state(&self) -> [u8; 32] {
        self.verified.origin
    }

    pub fn group(&self) -> u64 {
        self.verified.header.group
    }

    pub fn committed_index(&self) -> u64 {
        self.reader.state().hard.commit
    }
    pub fn enrolled(&self, descriptor: [u8; 32]) -> io::Result<bool> {
        self.reader.enrolled(descriptor)
    }

    /// The journal authenticates the manifest and checks the inventory.
    /// Call verify_checkpoint before consuming the image as recovery state.
    pub fn checkpoint(&self) -> Option<(Position, &Path)> {
        self.verified
            .image
            .as_ref()
            .map(|image| (image.reference.position, image.directory.as_path()))
    }

    /// Authenticate the entire image under the retained inspection lease.
    pub fn verify_checkpoint(&self) -> io::Result<()> {
        self.verified.image.as_ref()
            .ok_or_else(|| invalid("missing journal checkpoint"))?
            .verify_recovery()
    }

    /// Used only while holding the working-store inspection lease. The
    /// application has checked the file map and WAL and established that
    /// *all* its row tables are live hard links, with no WAL overlay.
    /// Authenticate the remaining tables before comparing metadata.
    pub fn verify_materialized_tip(
        &mut self,
        at: Position,
        linked_rows: &std::collections::BTreeSet<String>,
    ) -> io::Result<()> {
        if self.checkpoint().map(|(cut, _)| cut) != Some(at) {
            return Err(invalid("working state differs from checkpoint position"));
        }
        self.verify_checkpoint_files(|name| name.ends_with(".sst") && !linked_rows.contains(name))?;
        self.verified.materialized_tip = Some(at);
        Ok(())
    }

    /// A working store newer than the cut may still need a subset of the
    /// checkpoint as evidence. Check those files against the journal without
    /// conferring permission to restore the rest.
    pub fn verify_checkpoint_files(&self, needed: impl Fn(&str) -> bool) -> io::Result<()> {
        let image = self.verified.image.as_ref()
            .ok_or_else(|| invalid("missing journal checkpoint"))?;
        for entry in image.manifest_checked()?.files {
            if needed(&entry.name) {
                image.verify_file(&entry)?;
            }
        }
        Ok(())
    }
    pub fn replacing(&self, member: u64, at: Position, digest: [u8; 32]) -> bool {
        self.verified.image.as_ref().is_some_and(|image| {
            image.reference.replaced.contains(&crate::install_key(member, at, digest))
        })
    }

    /// A generic application may need the image to find the receipt below
    /// trailing controls. Authenticate it before handing out the directory,
    /// even if the working head is newer than the cut.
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
        self.verify_applied_receipts(
            applied,
            receipt,
            |cut| {
                self.verify_checkpoint().map_err(&error)?;
                let (_, path) = self.checkpoint().ok_or_else(|| error(invalid("missing journal checkpoint")))?;
                checkpoint(cut, path)
            },
            &error,
        )
    }

    /// Fold the retained journal forward from the authenticated cut
    /// independently of the data. Compare trailing controls back to the
    /// last application command or the already inspected checkpoint evidence.
    pub fn verify_applied_receipts<E, R>(
        &self,
        applied: Position,
        receipt: impl Fn(u64) -> Result<(u64, [u8; 32]), E>,
        checkpoint: impl FnOnce(Position) -> Result<R, E>,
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
        if let Some((p, _)) = self.checkpoint() {
            let image = checkpoint(p)?;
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

    pub(crate) fn into_parts(self) -> (Binding, Verified) {
        (self.reader.into_binding(), self.verified)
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
        Ok(Self { image, header, membership, origin, recovery, history, materialized_tip: None })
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
    /// Check the original committed prefix before a move or replay. A
    /// position below the retained log can still recover from the image.
    pub(crate) fn check_position(
        &self,
        state: &SavedState<Vec<u8>>,
        machine: &dyn StateMachine,
    ) -> Result<Position, HostError> {
        let applied = machine.recovery_position()?;
        if !membership_core::may_replay(self.recovery, applied.index, state.hard.commit)
            || applied.index == 0 && applied.term != 0
        {
            return Err(HostError::Corruption("application exceeds committed authority or lacks its origin".into()));
        }
        if applied.index >= state.snap_index && term(state, applied.index) != Some(applied.term) {
            return Err(HostError::Corruption(
                "application prefix differs from journal authority".into(),
            ));
        }
        Ok(applied)
    }

    /// The direct writer, Raft and offline restoration consume exactly the
    /// same authenticated checkpoint, tagged bytes and committed suffix.
    pub(crate) fn replay(
        &self,
        state: &SavedState<Vec<u8>>,
        history: &crate::history::History,
        machine: &dyn StateMachine,
    ) -> Result<Position, HostError> {
        let mut applied = self.check_position(state, machine)?;
        if let Some(image) = &self.image {
            let expected = image.reference.position;
            if applied.index <= expected.index {
                // Unbound hosts, offline recovery and a direct-to-Raft
                // handoff may not have gone through a paired preflight.
                if applied != expected || self.materialized_tip != Some(expected)
                    || !machine.reuses_materialized_tip()
                {
                    image.verify_recovery()?;
                }
                // A direct writer may have advanced the checkpoint before
                // handoff. Use the current authenticated journal boundary.
                let fingerprint = history.seal(expected.index).map_err(HostError::Corruption)?.fingerprint;
                machine.recovery_origin(&image.directory, expected, self.origin, fingerprint)?;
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
