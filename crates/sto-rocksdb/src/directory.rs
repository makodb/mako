//! Generation ownership and native-path publication. The public path is a
//! relative symlink into a sibling control directory. Native handles open the
//! resolved generation, so replacing the link never redirects a live handle.
use crate::{
    database::*,
    layout::{Store, META},
    Error, Result, Table,
};
use mako_rocksdb_store::{BlobOp, Blobs, BlockLayout, RocksBlobs};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

mod creation;
pub use creation::Creation;

/// Placement applies to just this application. The journal never inherits it.
#[derive(Clone, Debug, Default)]
pub enum Placement {
    #[default]
    Local,
    #[cfg(feature = "s3-sim")]
    Simulation(crate::Simulator),
}

pub(crate) struct Opened {
    pub root: PathBuf,
    pub public: PathBuf,
    pub name: String,
    pub rocks: Arc<Store>,
    pub lock: File,
}
pub fn control_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".mako");
    path.with_file_name(name)
}
fn sync(path: &Path) -> Result<()> {
    File::open(path)?.sync_all()?;
    Ok(())
}
fn metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let temporary = path.with_extension("next");
    if let Some(meta) = metadata(&temporary)? {
        if !meta.is_file() {
            return Err(Error::Corruption(
                "foreign temporary publication file".into(),
            ));
        }
        fs::remove_file(&temporary)?;
    }
    let mut file = File::create_new(&temporary)?;
    let adopting = path.ends_with("ADOPTING");
    cut(if adopting {
        "marker-created"
    } else {
        "selector-created"
    });
    file.write_all(bytes)?;
    cut(if adopting {
        "marker-written"
    } else {
        "selector-written"
    });
    file.sync_all()?;
    cut(if adopting {
        "marker-file"
    } else {
        "selector-file"
    });
    fs::rename(&temporary, path)?;
    cut(if adopting {
        "marker-renamed"
    } else {
        "selector-renamed"
    });
    sync(path.parent().unwrap())
}
pub(crate) fn selector(root: &Path) -> Result<String> {
    let name = fs::read_to_string(root.join("CURRENT")).map_err(Error::required)?;
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err(Error::Corruption("invalid generation manifest".into()));
    }
    Ok(name)
}
pub(crate) fn publish(root: &Path, public: &Path, name: &str) -> Result<()> {
    write(&root.join("CURRENT"), name.as_bytes())?;
    cut("selector");
    publish_link(root, public, name)?;
    Ok(())
}
fn publish_link(root: &Path, public: &Path, name: &str) -> Result<()> {
    let target = Path::new(
        root.file_name()
            .ok_or(Error::InvalidState("database root name"))?,
    )
    .join(name);
    if let Some(meta) = metadata(public)? {
        if !meta.is_symlink() {
            return Err(Error::Corruption(
                "native database path replaced by a directory/file".into(),
            ));
        }
        if fs::read_link(public)? == target {
            return Ok(());
        }
    }
    let mut tmp = public.as_os_str().to_owned();
    tmp.push(".mako-next");
    let tmp = PathBuf::from(tmp);
    if let Some(m) = metadata(&tmp)? {
        if !m.file_type().is_symlink() {
            return Err(Error::Corruption("foreign publication path".into()));
        }
        fs::remove_file(&tmp)?;
    }
    std::os::unix::fs::symlink(target, &tmp)?;
    cut("link-temp");
    fs::rename(&tmp, public)?;
    cut("link-renamed");
    sync(public.parent().unwrap())?;
    cut("link");
    Ok(())
}

/// Transfer the very same lease from read-only inspection to the writer.
pub struct Directory {
    pub(crate) root: PathBuf,
    public: PathBuf,
    lock: File,
    pub(crate) creation: Option<Creation>,
    // A checked working reader can be handed to the writer under this lease.
    pub(crate) inspected: Option<Arc<RocksBlobs>>,
    local_journal: bool,
}

// NFS requires a writable descriptor for an exclusive flock, even on an empty file.
fn open_lock_file(path: &Path) -> std::io::Result<File> {
    File::options().read(true).write(true).open(path)
}

/// Backups can omit the empty controller LOCK. Restoring just that file
/// before inspection is allowed. Never truncate an existing lock, follow a
/// dangling link to create its target, or create the parent on reopen.
pub fn lock_controller(root: &Path) -> Result<File> {
    let path = root.join("LOCK");
    let file = match open_lock_file(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match File::create_new(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => open_lock_file(&path)?,
            result => result?,
        },
        result => result?,
    };
    file.try_lock().map_err(std::io::Error::from)?;
    Ok(file)
}

pub(crate) fn lock(path: &Path, create: bool) -> Result<Directory> {
    let public = std::path::absolute(path)?;
    let public = public
        .parent()
        .ok_or(Error::InvalidState(
            "database path cannot be filesystem root",
        ))?
        .join(
            public
                .file_name()
                .ok_or(Error::InvalidState("database path needs a name"))?,
        );
    let root = control_path(&public);
    // Refuse a bytewise database without even creating a controller or
    // restoring its omitted LOCK. This is only a compatibility probe. A
    // stopped copy is inspected again under the lease before recovery.
    if !root.join("LOCK").try_exists()? {
        if root.join("CURRENT").try_exists()? {
            let name = selector(&root)?;
            if !name.starts_with("s3-") {
                let reader = inspect_selected(&root, &root.join(name), BlockLayout::Default)?;
                check_format_version(&selected_format(&reader)?)?;
            }
        } else if create && public.join("CURRENT").try_exists()? {
            check_seed_history(&RocksBlobs::inspect_rows(
                &public,
                META,
                BlockLayout::Default,
            )?)?;
        }
    }
    if create {
        fs::create_dir_all(&root)?;
        cut("controller-created");
    }
    let lock = lock_controller(&root)?;
    cut("controller-locked");
    Ok(Directory {
        root,
        public,
        lock,
        creation: None,
        inspected: None,
        local_journal: false,
    })
}

fn selected_format(reader: &RocksBlobs) -> Result<Vec<u8>> {
    reader.get_cf(META, FORMAT)?.ok_or_else(|| {
        Error::Corruption("selected generation has no format metadata".into())
    })
}

// A selected generation can still be part of initial adoption. Only
// ordinary working data may have an interrupted final WAL batch.
pub(crate) fn inspect_selected(root: &Path, path: &Path, layout: BlockLayout) -> Result<RocksBlobs> {
    if pending(root)? {
        Ok(RocksBlobs::inspect_rows(path, META, layout)?)
    } else {
        Ok(RocksBlobs::inspect_working_rows(path, META, layout)?)
    }
}

pub(crate) fn pending(root: &Path) -> Result<bool> {
    match metadata(&root.join("ADOPTING"))? {
        Some(meta) if meta.is_file() => Ok(true),
        Some(_) => Err(Error::Corruption("invalid adoption marker".into())),
        None => Ok(false),
    }
}

fn check_controller(entries: impl Iterator<Item = std::io::Result<fs::DirEntry>>) -> Result<()> {
    for entry in entries {
        let name = entry?.file_name();
        if name != "LOCK" && name != "ADOPTING.next" {
            return Err(Error::Corruption(
                "unidentified database control directory".into(),
            ));
        }
    }
    Ok(())
}

fn adoption_identity(
    group: u64,
    durable: bool,
    distributed: bool,
    tables: Option<&[Table]>,
    placement: &Placement,
) -> Result<Vec<u8>> {
    let mut identity = format_bytes(group, durable);
    identity.push(u8::from(distributed));
    let location = match placement {
        Placement::Local => String::new(),
        #[cfg(feature = "s3-sim")]
        Placement::Simulation(s) => s.identity(),
    };
    identity.extend_from_slice(&(location.len() as u64).to_be_bytes());
    identity.extend_from_slice(location.as_bytes());
    if let Some(tables) = tables {
        let mut ids = std::collections::BTreeSet::new();
        let mut names = std::collections::BTreeSet::new();
        for table in tables {
            if table.id == 0
                || table.name.is_empty()
                || table.name.contains('\0')
                || table.name == META
                || !ids.insert(table.id)
                || !names.insert(&table.name)
            {
                return Err(Error::InvalidCommand("invalid adoption schema"));
            }
            identity.extend_from_slice(&table.id.to_be_bytes());
            identity.extend_from_slice(&(table.name.len() as u64).to_be_bytes());
            identity.extend_from_slice(table.name.as_bytes());
        }
    }
    Ok(identity)
}

pub(crate) fn check_adoption(
    root: &Path,
    group: u64,
    durable: bool,
    distributed: bool,
    tables: Option<&[Table]>,
    placement: &Placement,
) -> Result<()> {
    let layout = adoption_identity(group, durable, distributed, tables, placement)?;
    Creation::check_layout(root, &layout).map(drop)
}

// FORMAT, local ID, application profile and initial position are one batch.
// Only the earlier catalog and seed-count writes can be repeated separately.
// Do this before a writer can recover the WAL or publish the selector.
fn check_private_generation(
    generation: &Path,
    group: u64,
    durable: bool,
    distributed: bool,
    layout: BlockLayout,
    id: [u8; 32],
) -> Result<()> {
    if !generation.join("CURRENT").try_exists()? {
        return Ok(());
    }
    let native = RocksBlobs::inspect_rows(generation, META, layout)?;
    if !native.has_family(META) {
        return check_seed_history(&native);
    }
    let db = Store::from_native(Arc::new(native))?;
    // A private generation may contain the unmanaged seed, but neither
    // journal metadata nor a paged import can precede its publication.
    let mut logged = false;
    db.for_each_entry_from(crate::distributed::METADATA, 1, &mut |key, _| {
        logged = key.starts_with(crate::distributed::METADATA);
        Ok(false)
    })?;
    if !crate::creation_core::private_history(logged, db.history_mark().1)
        || db.get(crate::distributed::IMPORTING)?.is_some()
        || db.get(crate::history::CUTOFF_RECEIPT)?.is_some()
    {
        return Err(Error::Corruption(
            "private generation contains journal or import state".into(),
        ));
    }
    let Some(format) = db.get(FORMAT)? else {
        if db.get(crate::recovery::DATABASE_ID)?.is_some()
            || db.get(APPLIED)?.is_some()
            || db.get(GENERATION)?.is_some()
            || db.get(crate::distributed::PROFILE)?.is_some()
        {
            return Err(Error::Corruption(
                "incomplete database ID and format batch".into(),
            ));
        }
        return Ok(());
    };
    if crate::recovery::database_id(&db)? != id {
        return Err(Error::Corruption(
            "private generation database ID mismatch".into(),
        ));
    }
    if format != format_bytes(group, durable)
        || db.get(APPLIED)?.as_deref() != Some(&position_bytes(Default::default()))
        || db.get(GENERATION)?.as_deref() != Some(&1u64.to_be_bytes())
        || db.get(crate::distributed::PROFILE)?.as_deref()
            != distributed.then_some(crate::distributed::PROFILE_VALUE)
    {
        return Err(Error::Corruption(
            "invalid private generation format or position".into(),
        ));
    }
    Ok(())
}

/// Preflight synchronous creation before opening a sibling store for writing.
/// A shared runtime member supplies its distributed schema. A native document
/// store has no such schema. The writer repeats both checks under its lease.
pub fn check_unpublished(
    path: &Path,
    group: u64,
    tables: Option<&[Table]>,
    layout: BlockLayout,
) -> Result<()> {
    if !control_path(path).try_exists()? {
        return Ok(());
    }
    lock(path, false)?.check_unpublished(group, tables, layout, &Placement::Local)
}

impl Directory {
    /// Prepare the working generation for a possible direct journal binding.
    /// The native writer stays synchronous until that binding succeeds.
    pub fn enable_local_journal(&mut self) {
        self.local_journal = true;
    }

    /// Retain this very lease through all remaining sibling inspections and
    /// into the creation of the private generation.
    pub fn check_unpublished(
        &self,
        group: u64,
        tables: Option<&[Table]>,
        layout: BlockLayout,
        placement: &Placement,
    ) -> Result<()> {
        let root = &self.root;
        if root.join("CURRENT").try_exists()? {
            return Err(Error::InvalidState("database selected during preflight"));
        }
        if !pending(root)? {
            return check_controller(fs::read_dir(root)?);
        }
        check_adoption(root, group, true, tables.is_some(), tables, placement)?;
        check_private_generation(
            &root.join("generation-0"),
            group,
            true,
            tables.is_some(),
            layout,
            self.creation()?
                .ok_or_else(|| Error::Corruption("missing adoption identity".into()))?
                .id,
        )
    }
}

pub(crate) fn open(
    directory: Directory,
    group: u64,
    durable: bool,
    distributed: bool,
    tables: Option<&[Table]>,
    block_layout: BlockLayout,
    placement: &Placement,
) -> Result<Opened> {
    let Directory {
        root,
        public,
        lock,
        creation,
        inspected,
        local_journal,
    } = directory;
    let writes = if local_journal && durable && distributed && matches!(placement, Placement::Local)
    {
        mako_rocksdb_store::Durability::Journal
    } else {
        durability(durable)
    };
    let resuming = pending(&root)?;
    let record = if resuming {
        let layout = adoption_identity(group, durable, distributed, tables, placement)?;
        let stored = Creation::check_layout(&root, &layout)?;
        if creation
            .as_ref()
            .is_some_and(|expected| *expected != stored)
        {
            return Err(Error::Corruption(
                "database creation identity changed".into(),
            ));
        }
        Some(stored)
    } else {
        creation
    };
    if root.join("CURRENT").try_exists()? {
        // A prior stop can make a selector rename or marker removal visible
        // before its fsync. Complete the barrier before any new journal writes.
        sync(&root)?;
        let name = selector(&root)?;
        // Native writable open can replay a WAL, rewrite the manifest or
        // rotate LOG. Validate the format even for an idle member at zero.
        let path = root.join(&name);
        let reader = if matches!(placement, Placement::Local) {
            if name.starts_with("s3-") {
                return Err(Error::InvalidState(
                    "cloud generation requires its explicit placement",
                ));
            }
            let reader = match inspected {
                Some(reader) => reader,
                None => Arc::new(inspect_selected(&root, &path, block_layout)?),
            };
            let format = selected_format(&reader)?;
            check_format_version(&format)?;
            if format == format_bytes(group, !durable) {
                return Err(Error::Corruption("database durability mode mismatch".into()));
            }
            if format != format_bytes(group, durable) {
                return Err(Error::WrongGroup);
            }
            Some(reader)
        } else {
            None
        };
        let rocks = Arc::new(match placement {
            Placement::Local if resuming => {
                Store::open_existing_strict(&root.join(&name), writes, block_layout)?
            }
            Placement::Local => Store::from_native(Arc::new(RocksBlobs::reopen_working_rows::<crate::row::Collapsed>(
                &path,
                META,
                writes,
                block_layout,
                reader.as_deref().expect("local generation inspected"),
            )?))?,
            #[cfg(feature = "s3-sim")]
            Placement::Simulation(base) => {
                Store::from_native(Arc::new(RocksBlobs::reopen_s3(&root, &name, base, META)?))?
            }
        });
        publish_link(&root, &public, &name)?;
        if resuming {
            // An earlier link rename can be visible before the parent sync.
            sync(public.parent().unwrap())?;
        }
        return Ok(Opened {
            root,
            public,
            name,
            rocks,
            lock,
        });
    }
    let source = metadata(&public)?;
    if !matches!(placement, Placement::Local) && source.is_some() {
        return Err(Error::InvalidState(
            "cloud creation requires a fresh path or explicit rebuild",
        ));
    }
    let record = match record {
        Some(record) => record,
        None => Creation::new(Vec::new())?,
    };
    let identity = record.encode(adoption_identity(
        group,
        durable,
        distributed,
        tables,
        placement,
    )?);
    let pending = root.join("ADOPTING");
    if !resuming {
        check_controller(fs::read_dir(&root)?)?;
    }
    let name = "generation-0".to_owned();
    let generation = root.join(&name);
    if !generation.try_exists()? {
        if let Some(meta) = &source {
            if !meta.is_dir() {
                return Err(Error::Corruption("invalid unmanaged database path".into()));
            }
            if public.join("CURRENT").try_exists()? {
                let families = RocksBlobs::list_families(&public)?;
                if families.iter().any(|n| n == META) {
                    return Err(Error::Corruption(
                        "reserved metadata family in unmanaged database".into(),
                    ));
                }
                let tables = tables.ok_or(Error::InvalidState(
                    "native adoption requires an explicit schema",
                ))?;
                if families
                    .iter()
                    .any(|n| !tables.iter().any(|t| &t.name == n))
                    || tables.iter().any(|t| !families.contains(&t.name))
                {
                    return Err(Error::InvalidCommand(
                        "native column families differ from adoption schema",
                    ));
                }
                // Opening checks options and the native writer lease before
                // moving files. Adoption requires the previous writer stopped.
                let native = Arc::new(RocksBlobs::open_rows(
                    &public,
                    META,
                    durability(durable),
                    block_layout,
                    false,
                )?);
                validate_rows(&native, tables)?;
                cut("validated");
            } else if fs::read_dir(&public)?.next().transpose()?.is_some() {
                return Err(Error::Corruption(
                    "unidentified nonempty database directory".into(),
                ));
            }
        }
        // Failed preflight must leave the source retryable with corrected
        // options. Persist the identity only once validation has succeeded,
        // before the first move or metadata change.
        if !resuming {
            // Make the controller reachable before moving an unmanaged source.
            for ancestor in public.parent().unwrap().ancestors() {
                sync(ancestor)?;
                cut("controller-parent");
            }
            cut("controller");
            write(&pending, &identity)?;
        } else {
            sync(&root)?;
        }
        cut("marker");
        if source.is_some() {
            fs::rename(&public, &generation)?;
            cut("renamed-source");
        } else {
            fs::create_dir(&generation)?;
            cut("generation");
        }
        // Make the destination durable before syncing removal of the old name.
        sync(&root)?;
        if source.is_some() {
            cut("source-destination");
            sync(public.parent().unwrap())?;
            cut("source-parent");
        }
        cut("moved");
    } else {
        if source.is_some() {
            return Err(Error::Corruption(
                "both source and private generation present during adoption".into(),
            ));
        }
        // Finish either half of the cross-directory rename barrier on retry.
        check_private_generation(
            &generation,
            group,
            durable,
            distributed,
            block_layout,
            record.id,
        )?;
        sync(&root)?;
        sync(public.parent().unwrap())?;
    }
    let native = Arc::new(RocksBlobs::open_rows_with_filter::<crate::row::Collapsed>(
        &generation,
        META,
        writes,
        block_layout,
        true,
    )?);
    cut("native");
    native.ensure_metadata(META, block_layout)?;
    cut("family");
    let rocks = Arc::new(Store::from_native(native.clone())?);
    if rocks.get(FORMAT)?.is_none() {
        if let Some(tables) = tables {
            initialize_rows(&rocks, tables)?;
        }
        let format = format_bytes(group, durable);
        let position = position_bytes(Default::default());
        let initial_generation = 1u64.to_be_bytes();
        let database_id = record.id;
        let mut ops = vec![
            BlobOp::Put {
                key: crate::recovery::DATABASE_ID,
                val: &database_id,
            },
            BlobOp::Put {
                key: FORMAT,
                val: &format,
            },
            BlobOp::Put {
                key: APPLIED,
                val: &position,
            },
            BlobOp::Put {
                key: GENERATION,
                val: &initial_generation,
            },
        ];
        if distributed {
            ops.push(BlobOp::Put {
                key: crate::distributed::PROFILE,
                val: crate::distributed::PROFILE_VALUE,
            });
        }
        rocks.write_batch(&ops)?;
        cut("data-id");
        if !durable {
            // The ownership batch must outlive publication even when later
            // application commands use the weaker async durability profile.
            native.flush()?;
        }
        cut("ready");
    } else if !durable {
        native.flush()?;
    }
    #[cfg(feature = "s3-sim")]
    let (name, rocks) = match placement {
        Placement::Local => (name, rocks),
        Placement::Simulation(base) => {
            drop(rocks);
            drop(native);
            import_cloud(&root, &generation, base)?
        }
    };
    publish(&root, &public, &name)?;
    // ADOPTING remains until the runtime has established durable log authority.
    // A restart may finish that operation, but may never recreate a lost log
    // after complete_bootstrap removes this marker.
    sync(&root)?;
    cut("data-published");
    Ok(Opened {
        root,
        public,
        name,
        rocks,
        lock,
    })
}
// An unmanaged seed has no log or authenticated mark. Refuse a preexisting
// native low before creating the controller, then recheck under the writer
// lease before moving any files or recording ADOPTING.
fn check_seed_history(native: &RocksBlobs) -> Result<()> {
    for family in native.row_families(META) {
        if native.history_low(&family)?.is_some() {
            return Err(Error::InvalidCommand(
                "cannot adopt a seed with an unowned history low",
            ));
        }
    }
    Ok(())
}

fn validate_rows(native: &Arc<RocksBlobs>, tables: &[Table]) -> Result<()> {
    check_seed_history(native)?;
    let snapshot = native.snapshot()?;
    for table in tables {
        crate::row::visit_seed(&snapshot, &table.name, |_, _| Ok(()))?;
    }
    Ok(())
}
fn initialize_rows(rocks: &Store, tables: &[Table]) -> Result<()> {
    let mut hash = Sha256::new();
    hash.update(b"MAKO-NATIVE-BASELINE-01");
    let mut nonempty = false;
    let mut tables = tables.to_vec();
    tables.sort_by_key(|t| t.id);
    for table in &tables {
        // Tags distinguish table boundaries from arbitrary row bytes. Lengths
        // alone do not delimit a variable number of rows between table headers.
        hash.update([0]);
        hash.update(table.id.to_be_bytes());
        hash.update((table.name.len() as u64).to_be_bytes());
        hash.update(table.name.as_bytes());
        let id = table.id;
        rocks.write_batch(&[
            BlobOp::Put {
                key: &table_key(id),
                val: table.name.as_bytes(),
            },
            BlobOp::Put {
                key: &catalog_key(&table.name),
                val: &id.to_be_bytes(),
            },
        ])?;
        cut("catalog");
        let snapshot = rocks.native.snapshot()?;
        let mut count = 0u64;
        crate::row::visit_seed(&snapshot, &table.name, |key, value| {
            nonempty = true;
            hash.update([1]);
            hash.update((key.len() as u64).to_be_bytes());
            hash.update(key);
            hash.update((value.len() as u64).to_be_bytes());
            hash.update(value);
            count = count
                .checked_add(1)
                .ok_or_else(|| Error::Corruption("row count overflow".into()))?;
            Ok(())
        })?;
        hash.update([2]);
        rocks.write_batch(&[BlobOp::Put {
            key: &count_key(id),
            val: &count.to_be_bytes(),
        }])?;
        cut("metadata");
        cut("count");
    }
    if nonempty {
        rocks.write_batch(&[BlobOp::Put {
            key: crate::distributed::BASELINE,
            val: &hash.finalize(),
        }])?;
        cut("origin");
    }
    Ok(())
}

#[cfg(feature = "test-hooks")]
pub(crate) use mako_rocksdb_store::adoption_crash_point as cut;
#[cfg(not(feature = "test-hooks"))]
pub(crate) fn cut(_: &str) {}

#[cfg(feature = "s3-sim")]
pub(crate) fn import_cloud(
    root: &Path,
    source: &Path,
    base: &crate::Simulator,
) -> Result<(String, Arc<Store>)> {
    let (name, db) = RocksBlobs::import_s3(root, source, base, META)?;
    Ok((name, Arc::new(Store::from_native(Arc::new(db))?)))
}

#[cfg(feature = "s3-sim")]
impl Directory {
    pub(crate) fn recover_cloud(&self, image: &RocksBlobs, base: &crate::Simulator) -> Result<()> {
        let (name, verified) = image.copy_to_s3(&self.root, base, META)?;
        drop(verified);
        cut("cloud-recovered");
        publish(&self.root, &self.public, &name)
    }
}

#[cfg(feature = "s3-sim")]
pub(crate) fn lock_generation(path: &Path) -> Result<File> {
    let file = open_lock_file(&path.with_extension("lease")).map_err(Error::required)?;
    file.try_lock().map_err(std::io::Error::from)?;
    Ok(file)
}

/// Exclusive access to the dirty generation selected by a group member.
/// The caller keeps the group directory and its journal locked during replay.
#[cfg(feature = "s3-sim")]
pub struct DirtyGeneration {
    public: PathBuf,
    base: crate::Simulator,
    _lease: File,
    _controller: File,
}

#[cfg(feature = "s3-sim")]
impl DirtyGeneration {
    /// Check the local fences without attempting to open the dirty database.
    pub fn lock(public: &Path, base: &crate::Simulator) -> Result<Option<Self>> {
        let public = std::path::absolute(public)?;
        let root = control_path(&public);
        let controller = lock_controller(&root)?;
        let name = selector(&root)?;
        if name.len() != 35
            || !name.starts_with("s3-")
            || !name[3..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(Error::Corruption("invalid cloud generation".into()));
        }
        let path = root.join(&name);
        let lease = lock_generation(&path)?;
        let scope = base.child(&name).map_err(Error::Corruption)?;
        if path.with_extension("retired").try_exists()?
            || fs::read_to_string(path.with_extension("location")).map_err(Error::required)?
                != scope.identity()
        {
            return Err(Error::Corruption(
                "retired or foreign cloud generation".into(),
            ));
        }
        match fs::symlink_metadata(path.with_extension("dirty")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
            Ok(meta) if !meta.is_file() => {
                return Err(Error::Corruption("invalid cloud writer fence".into()));
            }
            Ok(_) => {}
        }
        Ok(Some(Self {
            public,
            base: base.clone(),
            _lease: lease,
            _controller: controller,
        }))
    }

    /// Import a checkpoint verified by offline group replay into a fresh
    /// namespace. A failed import leaves the selected writer fenced for retry.
    pub fn replace(self, image: &Path, expected: crate::Position) -> Result<()> {
        if !metadata(&image.join("STO-CHECKPOINT"))?.is_some_and(|m| m.is_file()) {
            return Err(Error::InvalidState("expected an offline group checkpoint"));
        }
        publish_import(&self.public, image, expected, &self.base)
    }
}

/// Called only while the offline rebuild holds the journal and controller locks.
#[cfg(feature = "s3-sim")]
pub fn import_rebuilt_s3(
    public: &Path,
    image: &Path,
    expected: crate::Position,
    base: &crate::Simulator,
) -> Result<()> {
    let public = std::path::absolute(public)?;
    let root = control_path(&public);
    let name = selector(&root)?;
    if root.join(&name) != image
        || name.starts_with("s3-")
        || !metadata(&root.join("MAKO-REBUILT"))?.is_some_and(|m| m.is_file())
    {
        return Err(Error::InvalidState("expected a verified local rebuild"));
    }
    publish_import(&public, image, expected, base)
}

#[cfg(feature = "s3-sim")]
fn publish_import(
    public: &Path,
    image: &Path,
    expected: crate::Position,
    base: &crate::Simulator,
) -> Result<()> {
    let root = control_path(public);
    let (next, rocks) = import_cloud(&root, image, base)?;
    if read_position(&rocks)? != expected {
        return Err(Error::Corruption("cloud import position mismatch".into()));
    }
    drop(rocks);
    if root.join(&next).with_extension("dirty").try_exists()? {
        return Err(Error::InvalidState("cloud generation failed to close"));
    }
    publish(&root, public, &next)
}

#[cfg(test)]
fn assert_read_write(file: &File) {
    use rustix::fs::{fcntl_getfl, OFlags};
    assert_eq!(fcntl_getfl(file).unwrap() & OFlags::ACCMODE, OFlags::RDWR);
}

#[cfg(all(test, feature = "s3-sim"))]
#[test]
fn dirty_generation_requires_both_locks_and_matching_scope() {
    let dir = tempfile::tempdir().unwrap();
    let public = dir.path().join("db");
    let root = control_path(&public);
    let base = crate::Simulator::new(1, "test", "group").unwrap();
    let name = format!("s3-{:032x}", 1);
    let path = root.join(&name);
    fs::create_dir(&root).unwrap();
    let controller = File::create_new(root.join("LOCK")).unwrap();
    fs::write(root.join("CURRENT"), &name).unwrap();
    fs::write(
        path.with_extension("location"),
        base.child(&name).unwrap().identity(),
    )
    .unwrap();
    let lock = || DirtyGeneration::lock(&public, &base);
    assert!(matches!(lock(), Err(Error::Corruption(_))));
    assert!(matches!(
        crate::recovery::Inspection::open(&public, 0, true, &Placement::Simulation(base.clone())),
        Err(Error::Corruption(_))
    ));
    assert!(RocksBlobs::reopen_s3(&root, &name, &base, META)
        .err()
        .unwrap()
        .is_corruption());
    assert!(!path.with_extension("dirty").exists());
    let lease = File::create_new(path.with_extension("lease")).unwrap();
    assert!(lock().unwrap().is_none());
    File::create_new(path.with_extension("dirty")).unwrap();
    assert!(DirtyGeneration::lock(&public, &base.child("other").unwrap()).is_err());
    let guard = lock().unwrap().unwrap();
    assert_read_write(&guard._controller);
    assert_read_write(&guard._lease);
    assert!(matches!(
        controller.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    assert!(matches!(
        lease.try_lock(),
        Err(fs::TryLockError::WouldBlock)
    ));
    assert!(guard.replace(dir.path(), Default::default()).is_err());
    assert_eq!(selector(&root).unwrap(), name);
    assert!(path.with_extension("dirty").is_file());
    lock().unwrap().unwrap();
    File::create_new(path.with_extension("retired")).unwrap();
    assert!(lock().is_err());
}

#[cfg(test)]
mod startup_tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn controller_lock_is_read_write_on_creation_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("LOCK");
        assert_read_write(&lock_controller(root).unwrap());
        fs::write(&path, b"preserve").unwrap();
        let held = lock_controller(root).unwrap();
        assert_read_write(&held);
        assert!(matches!(lock_controller(root), Err(Error::Busy(_))));
        assert_eq!(fs::read(path).unwrap(), b"preserve");
    }

    #[test]
    fn controller_lock_never_creates_a_parent_or_dangling_link_target() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        assert!(lock_controller(&missing).is_err());
        assert!(!missing.exists());
        let lock = dir.path().join("LOCK");
        symlink(&missing, &lock).unwrap();
        assert!(lock_controller(dir.path()).is_err());
        assert_eq!(fs::read_link(lock).unwrap(), missing);
        assert!(!missing.exists());
    }

    #[test]
    fn controller_iteration_reports_the_original_error() {
        let entries = std::iter::once(Err(std::io::Error::other("controller read error")));
        assert!(matches!(check_controller(entries),
            Err(Error::Storage(message)) if message.contains("controller read error")));
    }

    #[test]
    fn source_stat_failure_does_not_start_an_adoption() {
        let dir = tempfile::tempdir().unwrap();
        let public = dir.path().join("db");
        fs::create_dir(&public).unwrap();
        symlink("CURRENT", public.join("CURRENT")).unwrap();
        let open = || {
            Database::open_distributed_with_tables(
                &public,
                1,
                true,
                &[Table {
                    id: 1,
                    name: "default".into(),
                }],
            )
        };
        assert!(matches!(open(), Err(Error::Storage(_))));
        assert!(!pending(&control_path(&public)).unwrap());
        fs::remove_file(public.join("CURRENT")).unwrap();
        open().unwrap();
    }

    #[test]
    fn failed_marker_stat_cannot_publish_a_ready_database() {
        let dir = tempfile::tempdir().unwrap();
        let public = dir.path().join("db");
        let db = Database::open_distributed(&public, 1, true).unwrap();
        let root = control_path(&public);
        let moved = dir.path().join("saved");
        fs::rename(&root, &moved).unwrap();
        symlink(&root, &root).unwrap();
        assert!(matches!(db.complete_bootstrap(), Err(Error::Storage(_))));
        assert!(pending(&moved).unwrap());
        fs::remove_file(&root).unwrap();
        fs::rename(&moved, &root).unwrap();
        db.complete_bootstrap().unwrap();
        assert!(!pending(&root).unwrap());
    }
}
