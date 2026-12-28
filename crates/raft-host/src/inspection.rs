//! Evidence for an application that already owns durable data. Keep the
//! catalog and seed checks identical to normal host recovery while inspecting
//! the committed prefix before opening either native database for writing.
use crate::{
    durable, local, snapshot, Config, JournalPlacement, LocalConfig, Membership, Position,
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
    pub image: Option<snapshot::Image>,
    pub membership: Option<Membership>,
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
        let reader = Inspection::open(&config.directory, config.sync_writes, placement, |_| {
            Ok(local::authority(config))
        })?;
        let state = reader.state();
        if reader.sequence() != 0
            && (state.hard.term != 1
                || state.hard.commit != state.last()
                || state.snap_index != 0 && state.snap_term != 1)
        {
            return Err(invalid("invalid local journal authority"));
        }
        Self::checked(
            reader,
            &config.directory,
            config.group,
            config.create,
            None,
            database,
        )
    }

    pub fn replicated(
        config: &Config,
        placement: &JournalPlacement,
        database: &[u8],
    ) -> io::Result<Self> {
        let mut bootstrap = crate::Membership::default();
        let reader = Inspection::open(&config.directory, config.sync_writes, placement, |saved| {
            let (id, bytes, members) = durable::authority(config, Some(saved))?;
            bootstrap = members;
            Ok((id, bytes))
        })?;
        Self::checked(
            reader,
            &config.directory,
            config.group,
            config.create,
            Some(bootstrap),
            database,
        )
    }

    fn checked(
        reader: Inspection,
        root: &Path,
        group: u64,
        create: bool,
        membership: Option<Membership>,
        database: &[u8],
    ) -> io::Result<Self> {
        if reader.database() != database {
            return Err(invalid(
                "journal database ID mismatch: foreign journal authority",
            ));
        }
        if create && reader.sequence() != 0 {
            return Err(invalid(
                "log already contains records; reopen without create",
            ));
        }
        let verified = Verified::read(root, group, reader.state(), membership)?;
        Ok(Self { reader, verified })
    }

    pub fn committed_index(&self) -> u64 {
        self.reader.state().hard.commit
    }

    pub fn checkpoint(&self) -> Option<(Position, &Path)> {
        self.verified
            .image
            .as_ref()
            .map(|image| (image.reference.position, image.directory.as_path()))
    }

    /// Compare the applied position and the last application command. A Raft
    /// election or membership entry advances the position but carries no
    /// application bytes. Verify these receipts too, then continue back to
    /// the command they would otherwise hide. At a compacted boundary the
    /// application supplies the receipt from the authenticated checkpoint.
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
        if applied.index > self.committed_index() {
            return Err(error(invalid("journal behind the applied data")));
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
            let previous = if entry.data().is_none() && index > 1 {
                receipt(index - 1)?.1
            } else {
                [0; 32]
            };
            compare(index, p.term, entry.fingerprint(p, previous))?;
            if entry.data().is_some() {
                return Ok(());
            }
        }
        if let Some((p, path)) = self.checkpoint() {
            let image = checkpoint(p, path)?;
            let index = applied.index.min(cut);
            if index != 0 {
                // A control receipt includes its predecessor. The common
                // boundary therefore covers the whole trimmed control tail.
                let (term, digest) = image(index)?;
                compare(index, term, digest)?;
            }
        }
        if applied.index == 0 {
            compare(0, 0, [0; 32])?;
        }
        Ok(())
    }

    pub fn command(&self, index: u64) -> io::Result<(Position, crate::OrderedEntry<'_>)> {
        let (term, command) = self.reader.entry(index)?;
        let entry = crate::OrderedEntry::decode(command, self.verified.membership.is_some())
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
        root: &Path,
        group: u64,
        state: &SavedState<Vec<u8>>,
        mut membership: Option<Membership>,
    ) -> io::Result<Self> {
        let image = if let Some(name) = &state.image {
            let position = Position {
                index: state.snap_index,
                term: state.snap_term,
            };
            let (image, manifest) = snapshot::Image::from_journal(
                &RealFs::with_sync_writes(true),
                root,
                group,
                position,
                name,
            )?;
            if membership.is_some() {
                membership = Some(image.read_membership(&manifest)?);
            }
            Some(image)
        } else if state.snap_index != 0 {
            return Err(invalid("missing journal checkpoint"));
        } else {
            None
        };
        // Storage already checked every key, term bound and command tag.
        // Only the host knows whether a membership record is legal here.
        for (offset, (term, bytes)) in state.entries.iter().enumerate() {
            if membership.is_none() && *term != 1 {
                return Err(invalid("invalid local journal entry term"));
            }
            if let Some((&2, payload)) = bytes.split_first() {
                let current = membership
                    .as_mut()
                    .ok_or_else(|| invalid("membership in local journal"))?;
                let next: crate::Membership = crate::wire::decode(payload).map_err(invalid)?;
                let index = state.snap_index + offset as u64 + 1;
                if index <= state.hard.commit {
                    current
                        .successor(&next, Position { index, term: *term })
                        .map_err(invalid)?;
                    *current = next;
                }
            }
        }
        Ok(Self { image, membership })
    }
}
