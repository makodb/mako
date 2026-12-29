//! One enrollment owns both local databases and the document journal. The
//! directory lease excludes a standalone open until both stores own their
//! individual leases. A member keeps these IDs across checkpoint replacement.
use super::{journal_error, Config, Database, JournalPlacement, TABLE};
use crate::storage::cut;
use raft_host::{Bootstrap, Founding, JournalInspection};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use sto_rocksdb::{
    recovery::{new_id, Creation, Directory, Inspection},
    BlockLayout, Error, Placement, Result,
};

const CREATING: &str = "MAKO_REPLICA.creating";
const COMPLETE: &str = "MAKO_REPLICA";
const NEXT: &str = "MAKO_REPLICA.next";

fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Ok(true),
        Ok(_) => Err(Error::Corruption("invalid replica identity file".into())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn lock(path: &Path, create: bool) -> Result<File> {
    if create {
        fs::create_dir_all(path)?;
    }
    let lease = File::open(path)?;
    lease.try_lock().map_err(io::Error::from)?;
    Ok(lease)
}

pub(crate) fn standalone(path: &Path) -> Result<File> {
    let lease = lock(path, true)?;
    for name in [NEXT, CREATING, COMPLETE] {
        if exists(&path.join(name))? {
            return Err(Error::InvalidState(
                "replicated data requires the configured Mako Raft group",
            ));
        }
    }
    Ok(lease)
}

pub(crate) struct Enrollment {
    root: PathBuf,
    lease: File,
    pub(crate) config: Config,
    first: Founding,
    request: Founding,
    pending: bool,
    private: Creation,
    documents: Creation,
}

impl Enrollment {
    pub(crate) fn open(
        path: &Path,
        bootstrap: Option<u64>,
        configure: impl FnOnce(u64) -> (Config, Vec<u8>),
    ) -> Result<Self> {
        let lease = lock(path, bootstrap.is_some())?;
        let root = std::path::absolute(path)?;
        let pending = root.join(CREATING);
        let complete = root.join(COMPLETE);
        let next = root.join(NEXT);
        let creating = exists(&pending)?;
        let finished = exists(&complete)?;
        if finished && creating {
            return Err(Error::Corruption("conflicting replica identities".into()));
        }
        if finished && bootstrap.is_some() {
            return Err(Error::Corruption(
                "--makoRaftBootstrap requires an empty dbpath (replica bootstrap state is complete)".into(),
            ));
        }

        let mut saved = None;
        let (number, private, documents) = if creating || finished {
            let bytes = fs::read(if creating { &pending } else { &complete })?;
            let invalid = || Error::Corruption("invalid persisted replica identity".into());
            let (body, sum) = bytes.split_last_chunk::<32>().ok_or_else(invalid)?;
            if Sha256::digest(body).as_slice() != sum {
                return Err(invalid());
            }
            let (header, settings) = body.split_first_chunk::<72>().ok_or_else(invalid)?;
            let number = u64::from_be_bytes(header[..8].try_into().unwrap());
            if number == 0 || bootstrap.is_some_and(|n| n != number) {
                return Err(Error::Corruption(
                    "replica bootstrap group number changed".into(),
                ));
            }
            saved = Some(Founding::decode(settings).map_err(journal_error)?);
            (
                number,
                header[8..40].try_into().unwrap(),
                header[40..].try_into().unwrap(),
            )
        } else {
            let number = bootstrap.filter(|n| *n != 0).ok_or(Error::InvalidState(
                "missing replica identity, initial enrollment requires --makoRaftBootstrap",
            ))?;
            for entry in fs::read_dir(&root)? {
                if entry?.file_name() != NEXT {
                    return Err(Error::InvalidState(
                        "--makoRaftBootstrap requires an empty dbpath",
                    ));
                }
            }
            (number, new_id()?, new_id()?)
        };
        let (config, identity) = configure(number);
        if !config.sync_writes {
            return Err(Error::InvalidState(
                "replication requires durable Raft writes",
            ));
        }
        // Native STO assigns the physical table ID at the committed table
        // command's index. The schema and its request are fixed before that.
        let application = [TABLE.as_bytes(), b"\0", &identity].concat();
        let request = Founding::new(
            &config,
            &JournalPlacement::Local,
            &root,
            application,
            saved.as_ref().map(|f| f.group),
        )
        .map_err(journal_error)?;
        let first = saved.unwrap_or_else(|| request.clone());
        if first.application != request.application || first.node != request.node {
            return Err(Error::Corruption(
                "replica set name, member or peer mapping changed".into(),
            ));
        }
        // For a completed, moved pair give the more specific ID or history
        // diagnostic first. Check the path too before either writer opens.
        if !finished || !config.directory.try_exists()? {
            first.check(&request, true).map_err(journal_error)?;
        }
        let mut bytes = number.to_be_bytes().to_vec();
        bytes.extend(private);
        bytes.extend(documents);
        bytes.extend(first.encode().map_err(journal_error)?);
        let digest = Sha256::digest(&bytes);
        if !creating && !finished {
            Bootstrap::new(&root, &first, &request, &documents, false, None)
                .plan_data(bootstrap.is_some())
                .map_err(journal_error)?;
            if exists(&next)? {
                fs::remove_file(&next)?;
            }
            for parent in root.ancestors().skip(1) {
                File::open(parent)?.sync_all()?;
            }
            let mut file = File::create_new(&next)?;
            cut("mongo-identity-created");
            file.write_all(&bytes)?;
            file.write_all(&digest)?;
            cut("mongo-identity-written");
            file.sync_all()?;
            cut("mongo-identity-synced");
            fs::rename(next, pending)?;
            cut("mongo-identity-renamed");
        }
        // This also completes the directory barrier on an observed rename.
        lease.sync_all()?;
        let record = |id, role: &[u8]| Creation {
            id,
            settings: [role, &digest].concat(),
            journal: None,
        };
        Ok(Self {
            root,
            lease,
            config,
            first,
            request,
            pending: !finished,
            private: record(private, b"member-local"),
            documents: record(documents, b"documents"),
        })
    }

    pub(crate) fn finish(self) -> Result<()> {
        if self.pending {
            cut("mongo-before-finish");
            fs::rename(self.root.join(CREATING), self.root.join(COMPLETE))?;
            cut("mongo-finished");
            self.lease.sync_all()?;
        }
        Ok(())
    }

    pub(in crate::storage) fn inspect(&self) -> crate::error::Result<(Native, super::Documents)> {
        let private = self.root.join("member-local");
        let documents = self.root.join("documents");
        let control = sto_rocksdb::control_path(&documents);
        let started = !self.pending
            || control.join("ADOPTING").try_exists().map_err(Error::from)?
            || control.join("CURRENT").try_exists().map_err(Error::from)?
            || self.config.directory.try_exists().map_err(Error::from)?;
        // Before the document intent, fail before creating a private store.
        // Once the intent exists, validate it before checking its reservation.
        if !started {
            JournalInspection::require_no_allocation(&self.config.directory)
                .map_err(journal_error)?;
        }
        // A document intent can only follow a complete private store. Even
        // while enrolling we must never fabricate its lost member-local rows.
        if started && !private.join("CURRENT").try_exists().map_err(Error::from)? {
            return Err(crate::error::Error::bad_value(
                "missing member-local/CURRENT, restore this voter's private store before reopening the group",
            ));
        }
        if !self.pending
            && !documents
                .join("CURRENT")
                .try_exists()
                .map_err(Error::from)?
        {
            return Err(Error::InvalidState("missing replica application database").into());
        }
        let local = Native::inspect(&private, 1, &self.private, !started, false)?;
        let data = Native::inspect(
            &documents,
            self.config.group,
            &self.documents,
            self.pending,
            true,
        )?;
        let (pending, pin) = match &data {
            Native::Fresh(..) => (self.pending, None),
            Native::Selected(inspection, record) => {
                (inspection.bootstrap_pending()?, record.journal)
            }
        };
        let bootstrap = Bootstrap::new(
            &self.root,
            &self.first,
            &self.request,
            &self.documents.id,
            pending,
            pin,
        );
        let inspected = super::inspect(data, &self.config, bootstrap)?;
        self.first
            .check(&self.request, true)
            .map_err(journal_error)?;
        Ok((local, inspected))
    }
}

pub(in crate::storage) enum Native {
    Fresh(Directory, Creation),
    Selected(Inspection, Creation),
}

impl Native {
    fn inspect(
        path: &Path,
        group: u64,
        expected: &Creation,
        create: bool,
        replicated: bool,
    ) -> Result<Self> {
        let directory = Directory::acquire(path, create)?;
        let pending = directory.pending()?;
        let selected = directory.selected()?;
        let record = match directory.creation()? {
            Some(record)
                if record.id == expected.id
                    && record.settings == expected.settings
                    && (replicated || record.journal.is_none())
                    && (create || !pending) =>
            {
                record
            }
            None if create && !selected => expected.clone(),
            _ => {
                return Err(Error::Corruption(
                    "replica database bootstrap state mismatch".into(),
                ))
            }
        };
        let layout = BlockLayout::LargeValues;
        if !selected {
            if !create || record.journal.is_some() {
                return Err(Error::Corruption(
                    "missing replica application database".into(),
                ));
            }
            directory.check_unpublished(group, None, layout, &Placement::Local)?;
            return Ok(Self::Fresh(directory, record));
        }
        let data = Inspection::locked(directory, group, true, &Placement::Local, Some(layout))?;
        data.check_bootstrap(None)?;
        if record.id != data.evidence.database_id()? {
            return Err(Error::Corruption("replica database ID mismatch".into()));
        }
        Ok(Self::Selected(data, record))
    }

    pub(super) fn open(self, group: u64) -> Result<Arc<sto_rocksdb::Database>> {
        match self {
            Self::Fresh(directory, record) => {
                directory.create_native(record, group, BlockLayout::LargeValues)
            }
            Self::Selected(data, _) => data.reopen(None),
        }
    }

    pub(in crate::storage) fn private(self) -> Result<(Database, u64)> {
        let db = self.open(1)?;
        let result = Database::local(Arc::clone(&db), db.bootstrap_pending()?)?;
        cut("mongo-private-table");
        db.finish_creation(None)?;
        Ok(result)
    }
}
