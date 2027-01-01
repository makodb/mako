//! One checksummed publication. Keep the physical layout at the front, followed
//! by the application's opaque creation settings and the local database ID.
//! ADOPTING is renamed to CREATED only after the authority is durable. Both
//! names live outside generation directories, so installing a snapshot cannot
//! replace the recipient's local settings with the sender's.
use super::{metadata, pending, write, Directory};
use crate::{Database, Error, Result};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Creation {
    pub id: [u8; 32],
    pub settings: Vec<u8>,
    pub journal: Option<[u8; 32]>,
}

impl Creation {
    // A child can complete its own rename while the enclosing creation is
    // still pending. Bind that exception to a specific sibling publication
    // in an ancestor directory. A standalone database has no such prefix.
    fn parent_tag(name: &[u8]) -> [u8; 32] {
        Sha256::new()
            .chain_update(b"STO-PENDING-PARENT-01")
            .chain_update(name)
            .finalize()
            .into()
    }

    pub fn with_parent(mut self, pending_name: &str) -> Self {
        self.settings = [
            Self::parent_tag(pending_name.as_bytes()).as_slice(),
            &self.settings,
        ]
        .concat();
        self
    }

    pub(crate) fn has_parent(&self, name: &std::ffi::OsStr) -> bool {
        self.settings
            .starts_with(&Self::parent_tag(name.as_encoded_bytes()))
    }

    pub fn new(settings: Vec<u8>) -> Result<Self> {
        Ok(Self {
            id: crate::recovery::new_id()?,
            settings,
            journal: None,
        })
    }

    pub(super) fn encode(&self, mut layout: Vec<u8>) -> Vec<u8> {
        layout.extend_from_slice(&self.settings);
        layout.extend_from_slice(&(self.settings.len() as u64).to_be_bytes());
        layout.extend_from_slice(&self.id);
        layout.push(u8::from(self.journal.is_some()));
        layout.extend_from_slice(&self.journal.unwrap_or_default());
        layout.extend_from_slice(&Sha256::digest(&layout));
        layout
    }

    fn read(root: &Path, pending: bool) -> Result<(Vec<u8>, Self)> {
        let path = root.join(if pending { "ADOPTING" } else { "CREATED" });
        let invalid = || Error::Corruption("invalid adoption identity or creation record".into());
        let mut bytes = fs::read(path).map_err(Error::required)?;
        let (body, sum) = bytes.split_last_chunk::<32>().ok_or_else(invalid)?;
        if Sha256::digest(body).as_slice() != sum {
            return Err(invalid());
        }
        let (prefix, tail) = body.split_last_chunk::<73>().ok_or_else(invalid)?;
        let len = usize::try_from(u64::from_be_bytes(tail[..8].try_into().unwrap()))
            .map_err(|_| invalid())?;
        let offset = prefix.len().checked_sub(len).ok_or_else(invalid)?;
        let id = tail[8..40].try_into().unwrap();
        let journal = match tail[40] {
            0 if tail[41..] == [0; 32] => None,
            1 => Some(tail[41..].try_into().unwrap()),
            _ => return Err(invalid()),
        };
        bytes.truncate(prefix.len());
        let settings = bytes.split_off(offset);
        Ok((
            bytes,
            Self {
                id,
                settings,
                journal,
            },
        ))
    }

    /// Caller owns the controller lease, either through a Directory, an
    /// Inspection or a live Database.
    pub fn load(root: &Path) -> Result<Option<Self>> {
        use crate::creation_core::{choose_record, RecordName};
        let pending = pending(root)?;
        let created = metadata(&root.join("CREATED"))?.map(|m| m.is_file());
        let marked = match choose_record(pending, created) {
            RecordName::Absent => return Ok(None),
            RecordName::Adopting => true,
            RecordName::Created => false,
            RecordName::Conflict => {
                return Err(Error::Corruption(
                    "conflicting database bootstrap state".into(),
                ))
            }
        };
        let (layout, record) = Self::read(root, marked)?;
        crate::database::check_format_version(&layout)?;
        Ok(Some(record))
    }

    pub(super) fn check_layout(root: &Path, expected: &[u8]) -> Result<Self> {
        let (layout, record) = Self::read(root, true)?;
        if layout != expected {
            return Err(Error::Corruption(
                "interrupted adoption identity mismatch (format, layout, schema or placement)".into(),
            ));
        }
        Ok(record)
    }
}

impl Directory {
    pub fn acquire(path: &Path, create: bool) -> Result<Self> {
        super::lock(path, create)
    }

    pub fn selected(&self) -> Result<bool> {
        match metadata(&self.root.join("CURRENT"))? {
            Some(m) if m.is_file() || m.is_dir() => Ok(true),
            Some(_) => Err(Error::Corruption("invalid generation selector".into())),
            None => Ok(false),
        }
    }

    pub fn pending(&self) -> Result<bool> {
        pending(&self.root)
    }

    pub fn creation(&self) -> Result<Option<Creation>> {
        Creation::load(&self.root)
    }

    /// A native STO application can reserve its ID together with the other
    /// members of its creation record before selecting any generation.
    pub fn create_native(
        mut self,
        record: Creation,
        group: u64,
        layout: crate::BlockLayout,
    ) -> Result<std::sync::Arc<Database>> {
        self.creation = Some(record);
        Database::open_mode(
            self,
            group,
            true,
            false,
            None,
            layout,
            crate::Placement::Local,
        )
    }

    pub fn create(
        mut self,
        record: Creation,
        group: u64,
        sync: bool,
        tables: Option<&[crate::Table]>,
        placement: crate::Placement,
    ) -> Result<std::sync::Arc<Database>> {
        self.creation = Some(record);
        Database::open_locked(self, group, sync, tables, placement)
    }
}

impl Database {
    pub fn data_path(&self) -> &Path {
        &self.public
    }

    /// Low-level engine clients may supply an already opened, unbound store.
    /// They can assign its journal exactly once, before any log is published.
    pub fn bind_creation(&self, settings: &[u8]) -> Result<()> {
        let _gate = crate::mutex(&self.apply_gate);
        self.ensure_serving()?;
        let (layout, mut record) = Creation::read(&self.root, true)?;
        if record.id != self.database_id()?
            || !record.settings.is_empty()
            || record.journal.is_some()
            || settings.is_empty()
        {
            return Err(Error::Corruption("database creation already bound".into()));
        }
        record.settings = settings.to_vec();
        write(&self.root.join("ADOPTING"), &record.encode(layout))
    }

    /// Pin the exact local journal before retiring the marker. A stop between
    /// the two renames retains both the pending bit and the new evidence.
    pub fn finish_creation(&self, journal: Option<[u8; 32]>) -> Result<()> {
        let _gate = crate::mutex(&self.apply_gate);
        if !self.bootstrap_pending()? {
            return Ok(());
        }
        self.ensure_import_complete()?;
        let (layout, mut record) = Creation::read(&self.root, true)?;
        if record.id != self.database_id()?
            || (record.journal.is_some() && record.journal != journal)
        {
            return Err(Error::Corruption(
                "database or journal identity changed while opening".into(),
            ));
        }
        if !self.sync_writes {
            self.rocks().native.flush()?;
        }
        let pending = self.root.join("ADOPTING");
        if record.journal != journal {
            record.journal = journal;
            write(&pending, &record.encode(layout))?;
            super::cut("journal-pinned");
        }
        super::cut("before-remove");
        fs::rename(pending, self.root.join("CREATED"))?;
        super::cut("removed");
        super::sync(&self.root)?;
        super::cut("finished");
        Ok(())
    }
}
