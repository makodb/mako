//! Read-only recovery evidence under the same controller lease as the writer.
//! The journal must be checked before a writable native open or link repair.
//! The sole preflight creation allowed on reopen is a missing empty LOCK.
pub use crate::directory::{check_unpublished, lock_controller, Creation, Directory};
use crate::{
    database::{entry_key, format_bytes, read_position, FORMAT},
    directory::{self, Placement},
    distributed::{BASELINE, IDENTITY, METADATA, PROFILE, PROFILE_VALUE},
    layout::{Store, META},
    BlockLayout, Database, Error, Position, Result, Table,
};
use mako_rocksdb_store::{BlobOp, Blobs, RocksBlobs};
use std::{fs, io::Read, path::Path, sync::Arc};

// Part of the storage format. This identifies one local data/journal
// pair, independent of the shared seed digest and the user-visible schema.
pub(crate) const DATABASE_ID: &[u8] = &[0, b'J'];
pub(crate) const RECEIPT_BASE: &[u8] = &[0, b'F'];
pub(crate) const CONTINUATION: &[u8] = &[0, b'R'];
pub(crate) const PROTOCOL_BASE: &[u8] = &[0, 10, 6];

pub(crate) fn receipt_base(rocks: &Store, head: Position, distributed: bool) -> Result<u64> {
    let bytes = rocks.get(RECEIPT_BASE)?;
    if distributed && bytes != rocks.get(PROTOCOL_BASE)? {
        return Err(Error::Corruption("inconsistent checkpoint receipt boundaries".into()));
    }
    let Some(bytes) = bytes else { return Ok(0) };
    let base = u64::from_be_bytes(bytes.try_into()
        .map_err(|_| Error::Corruption("invalid checkpoint receipt boundary".into()))?);
    if base == 0 || base > head.index || fingerprint(rocks, base)?.0 > head.term {
        return Err(Error::Corruption("checkpoint receipt outside applied prefix".into()));
    }
    Ok(base)
}

// A stopped backup may later be paired with the journal of its direct
// continuation. Remember one authorization for the start of that writer,
// independently of the number of commands or checkpoints it produced. This
// is a one-way check of a supplied head, never a replay receipt.
fn authorization(at: Position, digest: &[u8; 32]) -> [u8; 32] {
    crate::command::digest(&[b"writer-start".as_slice(), &at.index.to_be_bytes(),
        &at.term.to_be_bytes(), digest].concat())
}

impl Database {
    pub(crate) fn continuation(&self, rocks: &Store, previous: Position) -> Result<Option<Vec<u8>>> {
        if previous.index == 0 ||
            previous.index != self.opened_at.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(None);
        }
        let (term, digest) = fingerprint(rocks, previous.index)?;
        if term != previous.term {
            return Err(Error::Corruption("invalid writer starting prefix".into()));
        }
        Ok(Some(authorization(previous, &digest).to_vec()))
    }
}

pub fn new_id() -> Result<[u8; 32]> {
    let mut id = [0; 32];
    fs::File::open("/dev/urandom")?.read_exact(&mut id)?;
    Ok(id)
}

pub(crate) fn database_id(rocks: &Store) -> Result<[u8; 32]> {
    rocks
        .get(DATABASE_ID)?
        .and_then(|v| v.try_into().ok())
        .ok_or_else(|| {
            Error::Corruption("missing or invalid database ID (unsupported storage format)".into())
        })
}

impl Database {
    pub fn database_id(&self) -> Result<[u8; 32]> {
        self.ensure_serving()?;
        database_id(&self.rocks())
    }

    /// Read the previous ordered receipt without enumerating the prefix.
    pub fn entry_fingerprint(&self, index: u64) -> Result<[u8; 32]> {
        self.ensure_serving()?;
        Ok(fingerprint(&self.rocks(), index)?.1)
    }

    /// Only for a private, fresh offline reconstruction from an authenticated
    /// journal. No existing database may be rebound, even at position zero.
    pub fn create_for_rebuild(
        path: &Path,
        group: u64,
        tables: Option<&[Table]>,
        id: [u8; 32],
    ) -> Result<Arc<Self>> {
        if path.try_exists()? {
            return Err(Error::InvalidState("rebuild needs a fresh data path"));
        }
        fs::create_dir(directory::control_path(path))?;
        let mut directory = directory::lock(path, true)?;
        directory.creation = Some(Creation {
            id,
            settings: Vec::new(),
            journal: None,
        });
        Self::open_locked(directory, group, true, tables, Placement::Local)
    }

    /// A transferred image contains the sender's local binding. Change only
    /// the private copy before selecting it. The host's image stays immutable.
    pub(crate) fn retain_database_id(&self, staged: &Store) -> Result<()> {
        let id = self.database_id()?;
        if database_id(staged)? != id {
            staged.write_batch(&[BlobOp::Put {
                key: DATABASE_ID,
                val: &id,
            }])?;
            if !self.sync_writes {
                staged.native.flush()?;
            }
        }
        Ok(())
    }
}

/// A stopped application's selected generation or a host's immutable image.
pub struct Evidence {
    rocks: Store,
    #[cfg(feature = "s3-sim")]
    _temporary: Option<tempfile::TempDir>,
}

impl Evidence {
    fn read(rocks: RocksBlobs, group: u64, sync: bool, distributed: bool) -> Result<Self> {
        let rocks = Store::from_native(Arc::new(rocks))?;
        if rocks.get(FORMAT)?.as_deref() != Some(&format_bytes(group, sync))
            || rocks.get(PROFILE)?.as_deref() != distributed.then_some(PROFILE_VALUE)
        {
            return Err(Error::Corruption(
                "unsupported data format, owner or durability policy".into(),
            ));
        }
        database_id(&rocks)?;
        Ok(Self {
            rocks,
            #[cfg(feature = "s3-sim")]
            _temporary: None,
        })
    }

    pub fn checkpoint(
        path: &Path,
        group: u64,
        sync: bool,
        expected: Position,
        distributed: bool,
    ) -> Result<Self> {
        crate::checkpoint::validate_identity(path, group, expected, sync, distributed)?;
        let rocks = Store::from_native(Arc::new(RocksBlobs::inspect_rows(
            path,
            META,
            BlockLayout::Default,
        )?))?;
        crate::checkpoint::validate_contents(&rocks, group, expected, sync, distributed)?;
        Ok(Self {
            rocks,
            #[cfg(feature = "s3-sim")]
            _temporary: None,
        })
    }

    pub fn database_id(&self) -> Result<[u8; 32]> {
        database_id(&self.rocks)
    }

    pub fn has_rows(&self) -> Result<bool> {
        crate::distributed::has_rows(&self.rocks)
    }

    pub fn pending_import(&self) -> Result<Option<[u8; 32]>> {
        crate::distributed::read_import(&self.rocks)
    }

    pub fn initial_state_id(&self) -> Result<[u8; 32]> {
        self.rocks.get(BASELINE)?.map_or(Ok([0; 32]), |bytes| {
            bytes
                .try_into()
                .map_err(|_| Error::Corruption("invalid initial state ID".into()))
        })
    }

    pub fn identity(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.rocks.get(IDENTITY)?)
    }

    pub fn receipt_base(&self) -> Result<u64> {
        receipt_base(&self.rocks, self.position()?, true)
    }

    /// Neither copy may be mutated before an equal-position comparison.
    pub fn verify_same_contents(&self, image: &Self) -> Result<()> {
        crate::checkpoint::verify_same_contents(&self.rocks, &image.rocks)
    }

    pub fn history_evidence(&self) -> Result<crate::history::Evidence> {
        crate::history::evidence(&self.rocks)
    }

    pub fn history_mark(&self) -> crate::history::Mark {
        self.rocks.history_mark()
    }

    pub fn history_cutoff(&self) -> crate::MakoTimestamp {
        self.rocks.cutoff()
    }

    pub fn position(&self) -> Result<Position> {
        read_position(&self.rocks)
    }

    /// Read a single application-defined key without loading transactions or rows.
    pub fn metadata(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        Ok(self.rocks.get(&[METADATA, key].concat())?)
    }

    /// Ordered protocol metadata under the read-only lease.
    pub fn visit_metadata(&self, visit: &mut dyn FnMut(&[u8], &[u8]) -> bool) -> Result<()> {
        crate::distributed::visit_metadata(&self.rocks, visit)
    }

    /// A composite checkpoint also verifies its complete member prefix.
    pub fn checkpoint_metadata(&self) -> Result<crate::distributed::Metadata> {
        crate::distributed::read_metadata(&self.rocks)
    }

    /// Files backing a read-only inspection of the immutable metadata family.
    pub fn metadata_tables(&self) -> Result<std::collections::BTreeSet<String>> {
        Ok(self.rocks.native.family_tables(META)?)
    }

    /// Under both controller leases, decide whether an exact-tip reopen
    /// can keep its existing rows. Any uncertainty requires a full check.
    /// The caller still authenticates the image metadata and compares it
    /// with the working state before either writer is admitted.
    pub fn linked_checkpoint_rows(&self, path: &Path) -> Option<std::collections::BTreeSet<String>> {
        let native = RocksBlobs::inspect_rows(path, META, BlockLayout::Default).ok()?;
        let image = Store::from_native(Arc::new(native)).ok()?;
        crate::checkpoint::linked_row_tables(&self.rocks, &image)
    }

    /// The receipt is in the same atomic write as APPLIED and the row changes.
    pub fn fingerprint(&self, index: u64) -> Result<(u64, [u8; 32])> {
        fingerprint(&self.rocks, index)
    }
    pub fn continues(&self, at: Position, digest: [u8; 32]) -> Result<bool> {
        Ok(self.rocks.get(CONTINUATION)?.as_deref() == Some(&authorization(at, &digest)))
    }
}

pub(crate) fn fingerprint(rocks: &Store, index: u64) -> Result<(u64, [u8; 32])> {
    if index == 0 {
        return Ok((0, [0; 32]));
    }
    let receipt = rocks
        .get(&entry_key(index))?
        .filter(|r| r.len() == 40)
        .ok_or_else(|| Error::Corruption("missing or invalid applied fingerprint".into()))?;
    Ok((
        u64::from_be_bytes(receipt[..8].try_into().unwrap()),
        receipt[8..].try_into().unwrap(),
    ))
}

/// The read handle closes before opening a writer, without unlocking LOCK.
pub struct Inspection {
    pub evidence: Evidence,
    directory: Directory,
    group: u64,
    sync: bool,
    placement: Placement,
    native: Option<BlockLayout>,
    #[cfg(feature = "s3-sim")]
    dirty: Option<fs::File>,
}

impl Inspection {
    pub fn enable_local_journal(&mut self) {
        self.directory.enable_local_journal();
    }

    pub fn bootstrap_pending(&self) -> Result<bool> {
        directory::pending(&self.directory.root)
    }

    /// Validate the complete creation intent while all related stores are
    /// still read-only. Tables are supplied in the same ID order as reopen.
    pub fn check_bootstrap(&self, tables: Option<&[Table]>) -> Result<bool> {
        if !self.bootstrap_pending()? {
            return Ok(false);
        }
        directory::check_adoption(
            &self.directory.root,
            self.group,
            self.sync,
            self.native.is_none(),
            tables,
            &self.placement,
        )?;
        Ok(true)
    }

    pub fn open(path: &Path, group: u64, sync: bool, placement: &Placement) -> Result<Self> {
        Self::inspect(path, group, sync, placement, None)
    }

    /// Native STO frame replication has no distributed transaction metadata.
    pub fn native(path: &Path, group: u64, layout: BlockLayout) -> Result<Self> {
        Self::inspect(path, group, true, &Placement::Local, Some(layout))
    }

    fn inspect(
        path: &Path,
        group: u64,
        sync: bool,
        placement: &Placement,
        native: Option<BlockLayout>,
    ) -> Result<Self> {
        Self::locked(
            directory::lock(path, false)?,
            group,
            sync,
            placement,
            native,
        )
    }

    pub fn locked(
        directory: Directory,
        group: u64,
        sync: bool,
        placement: &Placement,
        native: Option<BlockLayout>,
    ) -> Result<Self> {
        Self::read_locked(directory, group, sync, placement, native, None)
    }

    /// Only the pending record permits recovery of an unclean first writer.
    pub fn creating(
        directory: Directory,
        group: u64,
        sync: bool,
        placement: &Placement,
        id: [u8; 32],
    ) -> Result<Self> {
        if !directory.pending()?
            || directory
                .creation()?
                .is_none_or(|record| record.id != id || record.settings.is_empty())
        {
            return Err(Error::Corruption("unbound creation recovery".into()));
        }
        Self::read_locked(directory, group, sync, placement, None, Some(id))
    }

    /// A member whose own rename finished still needs the parent's pending
    /// publication. Require the exact sealed member and the matching intent
    /// on disk while the caller holds the parent lease.
    pub fn finishing_member(
        directory: Directory,
        group: u64,
        placement: &Placement,
        expected: &Creation,
        intent: &Path,
        contents: &[u8],
    ) -> Result<Self> {
        let path = std::path::absolute(intent)?;
        if expected.journal.is_none()
            || directory.pending()?
            || directory.creation()?.as_ref() != Some(expected)
            || !path
                .file_name()
                .is_some_and(|name| expected.has_parent(name))
            || !path
                .parent()
                .is_some_and(|root| directory.root.starts_with(root))
            || !fs::symlink_metadata(&path)
                .map_err(Error::required)?
                .is_file()
            || fs::read(&path).map_err(Error::required)? != contents
        {
            return Err(Error::Corruption(
                "missing pending parent publication".into(),
            ));
        }
        Self::read_locked(directory, group, true, placement, None, Some(expected.id))
    }

    fn read_locked(
        directory: Directory,
        group: u64,
        sync: bool,
        placement: &Placement,
        native: Option<BlockLayout>,
        creating: Option<[u8; 32]>,
    ) -> Result<Self> {
        #[cfg(feature = "s3-sim")]
        let mut dirty = None;
        let name = directory::selector(&directory.root)?;
        if name.starts_with("s3-") == matches!(placement, Placement::Local)
            && directory.pending()?
        {
            return Err(Error::Corruption(
                "interrupted data placement mismatch".into(),
            ));
        }
        let path = directory.root.join(&name);
        let evidence = match placement {
            Placement::Local if name.starts_with("s3-") => {
                return Err(Error::InvalidState(
                    "cloud generation requires its explicit placement",
                ));
            }
            Placement::Local => Evidence::read(
                directory::inspect_selected(&directory.root, &path, native.unwrap_or_default())?,
                group,
                sync,
                native.is_none(),
            )?,
            #[cfg(feature = "s3-sim")]
            Placement::Simulation(base) => {
                if !sync || !name.starts_with("s3-") {
                    return Err(Error::InvalidState(
                        "expected a synchronous cloud generation",
                    ));
                }
                let scope = base.child(&name).map_err(Error::Corruption)?;
                if !fs::symlink_metadata(path.with_extension("lease"))
                    .map_err(Error::required)?
                    .is_file()
                {
                    return Err(Error::Corruption("invalid cloud generation lease".into()));
                }
                if path.with_extension("retired").try_exists()?
                    || fs::read_to_string(path.with_extension("location"))
                        .map_err(Error::required)?
                        != scope.identity()
                {
                    return Err(Error::Corruption(
                        "retired or foreign cloud generation".into(),
                    ));
                }
                if path.with_extension("dirty").try_exists()? {
                    if creating.is_none() {
                        return Err(Error::InvalidState(
                            "cloud writer not clean, rebuild required",
                        ));
                    }
                    // Never open this generation for writing or remove its
                    // fence. Exclude its writer while taking the private copy
                    // and keep both leases through the replacement rename.
                    let lease = directory::lock_generation(&path)?;
                    let fence = fs::symlink_metadata(path.with_extension("dirty"))
                        .map_err(Error::required)?;
                    if !fence.is_file() || fence.len() != 0 {
                        return Err(Error::Corruption("invalid cloud creation fence".into()));
                    }
                    dirty = Some(lease);
                }
                // Cloud open refreshes manifests even for a reader. Give it a
                // private copy of local metadata and WAL, never a writer lease.
                let tmp = tempfile::tempdir()?;
                for file in fs::read_dir(&path).map_err(Error::required)? {
                    let file = file?;
                    let name = file.file_name();
                    if matches!(
                        name.to_str(),
                        Some("CURRENT" | "IDENTITY" | "CLOUDMANIFEST")
                    ) || file.path().extension().is_some_and(|ext| ext == "log")
                    {
                        fs::copy(file.path(), tmp.path().join(name))?;
                    }
                }
                let mut evidence = Evidence::read(
                    RocksBlobs::inspect_s3(tmp.path(), &scope, META)?,
                    group,
                    sync,
                    true,
                )?;
                evidence._temporary = Some(tmp);
                evidence
            }
        };
        if let Some(expected) = creating {
            if evidence.database_id()? != expected {
                return Err(Error::Corruption(
                    "journal database ID mismatch with creation record".into(),
                ));
            }
        }
        Ok(Self {
            evidence,
            directory,
            group,
            sync,
            placement: placement.clone(),
            native,
            #[cfg(feature = "s3-sim")]
            dirty,
        })
    }

    /// A completed but unpublished installation can be reused by recovery.
    /// Its name alone identifies a position, not the command at that cut.
    pub fn staged(&self, position: Position) -> Result<Option<Evidence>> {
        // Match publication's decision for this member. A covered cut will
        // never select a leftover private copy, even in a partially installed group.
        if !crate::checkpoint::needs_install(self.evidence.position()?, position)? {
            return Ok(None);
        }
        let name = crate::checkpoint::install_name(position);
        let path = self.directory.root.join(&name);
        if !path.try_exists()? {
            return Ok(None);
        }
        if name == directory::selector(&self.directory.root)? {
            return Err(Error::Corruption(
                "published generation behind install identity".into(),
            ));
        }
        Evidence::checkpoint(
            &path,
            self.group,
            self.sync,
            position,
            self.native.is_none(),
        )
        .map(Some)
    }

    pub fn reopen(self, tables: Option<&[Table]>) -> Result<Arc<Database>> {
        #[cfg(feature = "s3-sim")]
        if let (Some(_lease), Placement::Simulation(base)) = (&self.dirty, &self.placement) {
            // A normal open checks the marker before selecting a writer.
            // A replacement must pass the same check before rotating CURRENT.
            self.check_bootstrap(tables)?;
            // All members and the complete journal prefix have passed their
            // checks. Import precisely the inspection image (including WAL),
            // verify a cold read, and publish a clean, independent prefix.
            self.directory
                .recover_cloud(&self.evidence.rocks.native, base)?;
        }
        let mut directory = self.directory;
        if matches!(self.placement, Placement::Local) {
            directory.inspected = Some(self.evidence.rocks.native.clone());
        }
        drop(self.evidence);
        if let Some(layout) = self.native {
            return Database::open_mode(
                directory,
                self.group,
                self.sync,
                false,
                tables,
                layout,
                self.placement,
            );
        }
        Database::open_locked(
            directory,
            self.group,
            self.sync,
            tables,
            self.placement,
        )
    }
}
