//! Native checkpoint generations. The Raft host persists its snapshot authority
//! before calling publication; CURRENT selects the user-DB generation.
use crate::database::{
    durability, format_bytes, read_position, required_u64, Generation, FORMAT, GENERATION,
};
use crate::layout::Store as RocksBlobs;
use crate::{mutex, Database, Error, Position, Result};
use mako_rocksdb_store::Blobs;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{atomic::Ordering, Arc};

#[derive(Clone, Debug)]
pub struct Checkpoint {
    pub group: u64,
    pub position: Position,
    pub path: PathBuf,
}

pub(crate) fn install_name(position: Position) -> String {
    format!("install-{}-{}", position.index, position.term)
}

pub(crate) fn needs_install(current: Position, expected: Position) -> Result<bool> {
    if current.index == expected.index && current.term != expected.term {
        return Err(Error::Corruption("checkpoint term mismatch".into()));
    }
    Ok(current.index < expected.index)
}

/// Compare the state visible at a single applied position. Replicas can
/// have different local IDs, materialization batch sizes, physical histories
/// and receipt bases (a crash between sealing and folding the live prefix).
/// Capture under the writer gate and scan the pinned sequences outside it.
struct Contents {
    snapshot: mako_rocksdb_store::Snapshot,
    families: Vec<String>,
    cutoff: crate::MakoTimestamp,
    base: u64,
}

impl Contents {
    fn capture(store: &RocksBlobs) -> Result<Self> {
        let distributed = store.get(crate::distributed::PROFILE)?.is_some();
        let base = crate::recovery::receipt_base(store, read_position(store)?, distributed)?;
        let mut families = store.native.row_families(crate::layout::META);
        families.sort();
        Ok(Self {
            snapshot: store.native.snapshot()?,
            families,
            cutoff: store.cutoff(),
            base,
        })
    }

    fn digest(&self, first: u64, shared_rows: bool) -> Result<[u8; 32]> {
        use crate::recovery::{CONTINUATION, DATABASE_ID, PROTOCOL_BASE, RECEIPT_BASE};
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        let mut entry = |tag: u8, key: &[u8], value: &[u8]| {
            hash.update([tag]);
            for bytes in [key, value] {
                hash.update((bytes.len() as u64).to_be_bytes());
                hash.update(bytes);
            }
        };
        self.snapshot.scan_cf(
            crate::layout::META, b"", None, false, usize::MAX, &mut |key, value| {
                match key {
                    DATABASE_ID | CONTINUATION | RECEIPT_BASE | PROTOCOL_BASE => (),
                    // Even after every delete has collapsed, distinguish a
                    // database with managed writes from a pristine seed.
                    GENERATION => entry(0, key, &[u8::from(value != 1u64.to_be_bytes())]),
                    [0, 8, i @ ..] | [0, 10, 1, i @ ..]
                        if i.len() == 8 && i < first.to_be_bytes().as_slice() => (),
                    _ => entry(0, key, value),
                }
                Ok(true)
            },
        )?;
        for family in &self.families {
            entry(1, family.as_bytes(), &[]);
            if shared_rows {
                continue;
            }
            let mut covered: Option<Vec<u8>> = None;
            self.snapshot.scan_versions::<Error>(family, b"", None, |key, bytes, suffix| {
                if covered.as_deref() == Some(key) {
                    return Ok(true);
                }
                let version = crate::row::Version::from_entry_at(
                    bytes, crate::MakoTimestamp::MAX, suffix, self.cutoff,
                )?;
                // Decreasing timestamps. Keep the one live anchor, ignoring
                // obsolete versions and a logically retired delete. Its
                // original commit time is in the value even for a zero suffix.
                if version.time.timestamp() <= self.cutoff {
                    covered = Some(key.to_vec());
                }
                if !version.retired(self.cutoff) {
                    entry(2, key, bytes);
                }
                Ok(true)
            })?;
        }
        Ok(hash.finalize().into())
    }

    fn linked_row_tables(&self, other: &Self) -> Option<std::collections::BTreeSet<String>> {
        if self.families != other.families || self.cutoff != other.cutoff {
            return None;
        }
        self.snapshot.linked_row_tables(&other.snapshot, crate::layout::META)
    }

    fn verify(&self, image: &RocksBlobs) -> Result<()> {
        let other = Self::capture(image)?;
        let first = self.base.max(other.base);
        // The native checkpoint links immutable row tables. Sealing edits
        // only metadata. Compare that metadata in full even when both
        // pinned views necessarily see exactly the same row versions.
        let shared_rows = self.linked_row_tables(&other).is_some();
        if self.digest(first, shared_rows)? != other.digest(first, shared_rows)? {
            return Err(Error::Corruption(
                "journal history mismatch in equal-position checkpoint contents".into(),
            ));
        }
        Ok(())
    }
}

pub(crate) fn linked_row_tables(
    live: &RocksBlobs, image: &RocksBlobs,
) -> Option<std::collections::BTreeSet<String>> {
    Contents::capture(live).ok()?.linked_row_tables(&Contents::capture(image).ok()?)
}

pub(crate) fn verify_same_contents(left: &RocksBlobs, right: &RocksBlobs) -> Result<()> {
    Contents::capture(left)?.verify(right)
}

// The controller lease and apply gate serialize reclamation. CURRENT cannot
// name this directory, even if deletion stops after the very first unlink.
const DISCARD: &str = ".mako-reclaim";

pub(crate) fn finish_reclamation(root: &Path) -> Result<()> {
    let path = root.join(DISCARD);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
        Ok(meta) if !meta.is_dir() => {
            return Err(Error::Corruption("invalid generation disposal path".into()));
        }
        Ok(_) => {}
    }
    // Also sync on retry. The previous process may have stopped immediately
    // after rename, before the old name was durably gone.
    sync_directory(root)?;
    reclaim_cut("synced");
    // remove_dir_all has no per-file callback. Split off one real unlink
    // for the crash fixture so the parent can stop us with a partial tree.
    #[cfg(feature = "test-hooks")]
    if std::env::var("STO_ROCKS_RECLAIM_CRASH").as_deref() == Ok("unlinked") {
        fs::remove_file(path.join("STO-CHECKPOINT"))?;
        reclaim_cut("unlinked");
    }
    fs::remove_dir_all(path)?;
    reclaim_cut("removed");
    sync_directory(root)?;
    reclaim_cut("finished");
    Ok(())
}

fn reclaim_cut(point: &str) {
    #[cfg(feature = "test-hooks")]
    if std::env::var("STO_ROCKS_RECLAIM_CRASH").as_deref() == Ok(point) {
        let signal = PathBuf::from(
            std::env::var_os("STO_ROCKS_RECLAIM_READY").expect("reclamation fixture"),
        );
        let tmp = signal.with_extension("tmp");
        fs::write(&tmp, point)
            .and_then(|()| fs::rename(tmp, signal))
            .expect("notify reclamation fixture");
        loop {
            std::thread::park();
        }
    }
    #[cfg(not(feature = "test-hooks"))]
    let _ = point;
}

impl Database {
    // The native capture verifies all files, families and the sequence. Also
    // check the application cut through the ordinary local reader before the
    // host is allowed to make this artifact its new trim boundary.
    #[cfg(feature = "s3-sim")]
    fn verify_portable(&self, path: &Path, position: Position, live: &RocksBlobs) -> Result<()> {
        if matches!(self.placement, crate::Placement::Local) {
            return Ok(());
        }
        validate_identity(
            path,
            self.group,
            position,
            self.sync_writes,
            self.distributed,
        )?;
        let image = self.inspect_source(path, position)?;
        if self.distributed
            && (crate::history::evidence(&image)? != crate::history::evidence(live)?
                || image.get(crate::distributed::IDENTITY)?
                != live.get(crate::distributed::IDENTITY)?
                || crate::distributed::read_metadata(&image)?
                    != crate::distributed::read_metadata(live)?)
        {
            return Err(Error::Corruption(
                "portable checkpoint protocol mismatch".into(),
            ));
        }
        Ok(())
    }

    pub fn checkpoint(&self, destination: &Path) -> Result<Checkpoint> {
        self.ensure_serving()?;
        let _gate = mutex(&self.apply_gate);
        self.ensure_import_complete()?;
        let rocks = self.rocks();
        let position = read_position(&rocks)?;
        rocks.checkpoint(destination)?;
        write_identity(
            destination,
            self.group,
            position,
            self.sync_writes,
            self.distributed,
        )?;
        sync_tree(destination)?;
        #[cfg(feature = "s3-sim")]
        self.verify_portable(destination, position, &rocks)?;
        self.reclaim_generations_locked()?;
        Ok(Checkpoint {
            group: self.group,
            position,
            path: destination.to_owned(),
        })
    }
    pub fn create_checkpoint(&self, destination: &Path, expected: Position) -> Result<()> {
        self.freeze_checkpoint(destination, expected)?;
        sync_tree(destination)
    }

    /// Freeze just the database and its identity. A host must finish and sync
    /// this private directory before publishing it as journal authority.
    pub fn freeze_checkpoint(&self, destination: &Path, expected: Position) -> Result<()> {
        self.ensure_serving()?;
        let _gate = mutex(&self.apply_gate);
        self.ensure_import_complete()?;
        let rocks = self.rocks();
        if read_position(&rocks)? != expected {
            return Err(Error::InvalidState("checkpoint position changed"));
        }
        rocks.checkpoint(destination)?;
        write_identity(
            destination,
            self.group,
            expected,
            self.sync_writes,
            self.distributed,
        )?;
        #[cfg(feature = "s3-sim")]
        self.verify_portable(destination, expected, &rocks)?;
        self.reclaim_generations_locked().map(|_| ())
    }

    /// Runs off the apply path on an unpublished native checkpoint. SST
    /// hardlinks are immutable. A new metadata batch belongs to this copy
    /// alone, and the writer is closed before manifest hashing starts.
    pub fn seal_checkpoint(&self, source: &Path, expected: Position, fingerprint: [u8; 32]) -> Result<()> {
        validate_identity(source, self.group, expected, self.sync_writes, self.distributed)?;
        if expected.index == 0 {
            if fingerprint != [0; 32] {
                return Err(Error::Corruption("nonempty checkpoint fingerprint at zero".into()));
            }
            return self.inspect_source(source, expected).map(drop);
        }
        let rocks = open_image(source, self.sync_writes, self.block_layout)?;
        validate_contents(&rocks, self.group, expected, self.sync_writes, self.distributed)?;
        if crate::recovery::fingerprint(&rocks, expected.index)? != (expected.term, fingerprint) {
            return Err(Error::Corruption("checkpoint differs from journal history".into()));
        }
        if prune_receipts(&rocks, expected, self.distributed)? {
            rocks.native.flush()?;
            // Keep tombstoned history out of snapshots sent to a new server.
            rocks.native.snapshot()?.compact_range_cf(crate::layout::META, &[0, 8], &[0, 11])?;
        }
        Ok(())
    }

    /// The journal now names a durable checkpoint. Later materialization may
    /// already have advanced the head. Leave those later entries untouched.
    pub fn compact_receipts(&self, cut: Position) -> Result<()> {
        if cut.index == 0 { return Ok(()); }
        let _gate = mutex(&self.apply_gate);
        self.ensure_serving()?;
        prune_receipts(&self.rocks(), cut, self.distributed).map(drop)
    }
    /// Always validate the source. Only a receiver behind the cut needs a
    /// private generation for publication.
    pub fn validate_checkpoint(&self, source: &Path, expected: Position) -> Result<()> {
        if needs_install(self.applied()?, expected)? {
            let _gate = mutex(&self.apply_gate);
            if self.stage_if_needed_locked(source, expected)?.is_some() {
                return Ok(());
            }
        }
        validate_identity(source, self.group, expected, self.sync_writes, self.distributed)?;
        let image = self.inspect_source(source, expected)?;
        self.compare_current(&image, expected)
    }

    fn compare_current(&self, image: &RocksBlobs, expected: Position) -> Result<()> {
        let live = {
            let _gate = mutex(&self.apply_gate);
            if self.applied()? != expected {
                return Ok(());
            }
            Contents::capture(&self.rocks())?
        };
        live.verify(image)
    }

    fn inspect_source(&self, path: &Path, expected: Position) -> Result<RocksBlobs> {
        let image =
            RocksBlobs::from_native(Arc::new(mako_rocksdb_store::RocksBlobs::inspect_rows(
                path,
                crate::layout::META,
                self.block_layout,
            )?))?;
        validate_contents(
            &image,
            self.group,
            expected,
            self.sync_writes,
            self.distributed,
        )?;
        Ok(image)
    }

    fn stage_if_needed_locked(&self, source: &Path, expected: Position) -> Result<Option<String>> {
        self.ensure_import_complete()?;
        validate_identity(
            source,
            self.group,
            expected,
            self.sync_writes,
            self.distributed,
        )?;
        if !needs_install(self.applied()?, expected)? {
            return Ok(None);
        }
        let name = install_name(expected);
        let target = self.root.join(&name);
        if target.try_exists()? {
            let current = self
                .generation
                .read()
                .unwrap_or_else(|error| error.into_inner());
            if current.name == name {
                return Err(Error::Corruption(
                    "published generation behind install identity".into(),
                ));
            }
            drop(current);
            // An abandoned transfer can come from another history with the
            // exact same index and term. Inspect both generations read-only
            // before consuming private metadata or publishing its selector.
            validate_identity(&target, self.group, expected, self.sync_writes, self.distributed)?;
            let offered = self.inspect_source(source, expected)?;
            let staged = self.inspect_source(&target, expected)?;
            let receipt = crate::recovery::fingerprint(&offered, expected.index)?;
            if receipt.0 != expected.term
                || crate::recovery::fingerprint(&staged, expected.index)? != receipt
            {
                return Err(Error::Corruption("staged checkpoint history mismatch".into()));
            }
            verify_same_contents(&staged, &offered)?;
            return Ok(Some(name));
        }
        // Verify the offered native format before making any change at
        // the receiver, even if the outer checkpoint marker is current.
        self.inspect_source(source, expected)?;
        let temporary = self
            .root
            .join(format!("staging-{}-{}", expected.index, expected.term));
        // This path is exclusively our unselected staging generation. A crash
        // during copy leaves it disposable; no CURRENT can ever name staging.
        if temporary.try_exists()? {
            fs::remove_dir_all(&temporary)?;
        }
        copy_tree(source, &temporary)?;
        validate_native(
            &temporary,
            self.group,
            expected,
            self.sync_writes,
            self.distributed,
        )?;
        sync_tree(&temporary)?;
        fs::rename(&temporary, &target)?;
        sync_directory(&self.root)?;
        Ok(Some(name))
    }
    /// Check the exact cut even if CURRENT already includes a later suffix.
    /// In that case the immutable image supplies the metadata without staging.
    pub fn distributed_checkpoint_state(
        &self,
        source: &Path,
        expected: Position,
        identity: &[u8],
    ) -> Result<(Position, crate::distributed::Metadata, crate::history::Evidence)> {
        self.ensure_distributed()?;
        let rocks = if !needs_install(self.applied()?, expected)? {
            validate_identity(source, self.group, expected, self.sync_writes, self.distributed)?;
            self.inspect_source(source, expected)?
        } else {
            let _gate = mutex(&self.apply_gate);
            match self.stage_if_needed_locked(source, expected)? {
                Some(name) => open_image(&self.root.join(&name), self.sync_writes, self.block_layout)?,
                None => self.inspect_source(source, expected)?,
            }
        };
        if rocks.get(crate::distributed::IDENTITY)?.as_deref() != Some(identity) {
            return Err(Error::Corruption(
                "checkpoint distributed schema mismatch".into(),
            ));
        }
        self.compare_current(&rocks, expected)?;
        Ok((
            read_position(&rocks)?,
            crate::distributed::read_metadata(&rocks)?,
            crate::history::evidence(&rocks)?,
        ))
    }
    /// Called after Raft snapshot authority is recorded. Only sync mode promises
    /// power-crash durability; async remains weak even after checkpoint work.
    pub fn publish_checkpoint(&self, source: &Path, expected: Position) -> Result<()> {
        let _gate = mutex(&self.apply_gate);
        let result = (|| {
            let Some(name) = self.stage_if_needed_locked(source, expected)? else {
                if self.applied()? == expected {
                    let offered = self.inspect_source(source, expected)?;
                    verify_same_contents(&self.rocks(), &offered)?;
                }
                return Ok(());
            };
            let (name, rocks) = match &self.placement {
                crate::Placement::Local => {
                    let writes = if self.rocks().native.supports_local_journal() {
                        mako_rocksdb_store::Durability::Journal
                    } else {
                        durability(self.sync_writes)
                    };
                    let rocks = Arc::new(RocksBlobs::open_existing_strict(
                        &self.root.join(&name),
                        writes,
                        self.block_layout,
                    )?);
                    (name, rocks)
                }
                #[cfg(feature = "s3-sim")]
                crate::Placement::Simulation(base) => {
                    crate::directory::import_cloud(&self.root, &self.root.join(&name), base)?
                }
            };
            if read_position(&rocks)? != expected {
                return Err(Error::Corruption("staged position changed".into()));
            }
            if rocks.cutoff() < self.history_cutoff() {
                return Err(Error::Corruption(
                    "checkpoint regresses history cutoff".into(),
                ));
            }
            self.retain_pending_receipt()?;
            rocks.activate_history(rocks.history_mark())?;
            self.retain_database_id(&rocks)?;
            let generation = required_u64(rocks.get(GENERATION)?, "checkpoint generation")?;
            let epoch = self
                .epoch
                .load(Ordering::Acquire)
                .checked_add(1)
                .ok_or(Error::VersionExhausted)?;
            // Host authority already exists. Persist the selected DB before
            // making it visible to any worker; restart uses this same selector.
            crate::directory::publish(&self.root, &self.public, &name)?;
            let old = std::mem::replace(
                &mut *self
                    .generation
                    .write()
                    .unwrap_or_else(|error| error.into_inner()),
                Generation { name, rocks },
            );
            mutex(&self.retired).push(old);
            self.epoch.store(epoch, Ordering::Release);
            self.read_epoch.store(epoch, Ordering::Release);
            self.opened_at.store(expected.index, Ordering::Relaxed);
            self.range.generation.store(generation, Ordering::Release);
            mutex(&self.metadata).clear();
            self.reclaim_generations_locked()?;
            Ok(())
        })();
        if result.is_err() {
            self.fence();
        }
        result
    }
    /// Reclaim unselected native generations after host recovery or during
    /// checkpoint maintenance. Raft's immutable artifacts live outside this
    /// root and remain recovery authority; a private staged copy can be rebuilt.
    /// Live native snapshots retain their generation's Arc until they close.
    pub fn reclaim_generations(&self) -> Result<usize> {
        let _gate = mutex(&self.apply_gate);
        self.reclaim_generations_locked()
    }
    fn reclaim_generations_locked(&self) -> Result<usize> {
        finish_reclamation(&self.root)?;
        let current = self
            .generation
            .read()
            .unwrap_or_else(|error| error.into_inner());
        let mut retired = mutex(&self.retired);
        // Closing RocksDB precedes unlinking its files. A sole owner here
        // proves that no transaction snapshot or native read handle remains.
        retired.retain(|generation| {
            Arc::strong_count(&generation.rocks) > 1 || generation.rocks.has_snapshot_leases()
        });
        let mut removed = 0;
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name == current.name
                || !owned_generation(name)
                || retired.iter().any(|generation| generation.name == name)
            {
                continue;
            }
            if !entry.file_type()?.is_dir() {
                return Err(Error::Corruption("non-directory generation".into()));
            }
            reclaim_cut("before-rename");
            fs::rename(entry.path(), self.root.join(DISCARD))?;
            reclaim_cut("renamed");
            finish_reclamation(&self.root)?;
            removed += 1;
        }
        Ok(removed)
    }
}
fn owned_generation(name: &str) -> bool {
    if name == "generation-0" {
        return true;
    }
    ["install-", "staging-"].iter().any(|prefix| {
        name.strip_prefix(prefix)
            .and_then(|suffix| suffix.split_once('-'))
            .is_some_and(|(index, term)| {
                index.parse::<u64>().is_ok() && term.parse::<u64>().is_ok()
            })
    })
}
fn identity(group: u64, position: Position, sync_writes: bool, distributed: bool) -> Vec<u8> {
    let mut bytes = if sync_writes {
        b"STO-CHECKPOINT-02".to_vec()
    } else {
        b"STO-CHECKPOINT-A2".to_vec()
    };
    if distributed {
        bytes.extend_from_slice(b"DISTRIBUTED-01");
    }
    bytes.extend_from_slice(&group.to_be_bytes());
    bytes.extend_from_slice(&position.index.to_be_bytes());
    bytes.extend_from_slice(&position.term.to_be_bytes());
    bytes
}
fn write_identity(
    path: &Path,
    group: u64,
    position: Position,
    sync_writes: bool,
    distributed: bool,
) -> Result<()> {
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path.join("STO-CHECKPOINT"))?;
    file.write_all(&identity(group, position, sync_writes, distributed))?;
    file.sync_all()?;
    Ok(())
}
pub(crate) fn validate_identity(
    path: &Path,
    group: u64,
    position: Position,
    sync_writes: bool,
    distributed: bool,
) -> Result<()> {
    if fs::read(path.join("STO-CHECKPOINT")).map_err(Error::required)?
        != identity(group, position, sync_writes, distributed)
    {
        return Err(Error::Corruption(
            "checkpoint identity or durability mode mismatch".into(),
        ));
    }
    Ok(())
}
fn validate_native(
    path: &Path,
    group: u64,
    position: Position,
    sync_writes: bool,
    distributed: bool,
) -> Result<()> {
    validate_identity(path, group, position, sync_writes, distributed)?;
    if !fs::metadata(path.join("CURRENT"))
        .map_err(Error::required)?
        .is_file()
    {
        return Err(Error::Corruption(
            "missing native checkpoint CURRENT".into(),
        ));
    }
    let rocks = open_image(path, sync_writes, crate::BlockLayout::Default)?;
    validate_contents(&rocks, group, position, sync_writes, distributed)
}
pub(crate) fn validate_contents(
    rocks: &RocksBlobs,
    group: u64,
    position: Position,
    sync_writes: bool,
    distributed: bool,
) -> Result<()> {
    let expected_format = format_bytes(group, sync_writes);
    if rocks.get(FORMAT)?.as_deref() != Some(expected_format.as_slice())
        || rocks.get(crate::distributed::PROFILE)?.as_deref()
            != distributed.then_some(crate::distributed::PROFILE_VALUE)
        || read_position(rocks)? != position
    {
        return Err(Error::Corruption(
            "native checkpoint identity mismatch (format, profile or position)".into(),
        ));
    }
    required_u64(rocks.get(GENERATION)?, "checkpoint generation")?;
    crate::recovery::database_id(rocks)?;
    if !distributed {
        crate::history::validate_native(rocks, position)?;
    }
    if distributed && crate::distributed::read_import(rocks)?.is_some() {
        return Err(Error::Corruption(
            "checkpoint contains an incomplete initial import".into(),
        ));
    }
    Ok(())
}
fn copy_tree(source: &Path, target: &Path) -> Result<()> {
    fs::create_dir(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let destination = target.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &destination)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), destination)?;
        } else {
            return Err(Error::Corruption(
                "checkpoint contains non-regular entry".into(),
            ));
        }
    }
    Ok(())
}
fn sync_tree(path: &Path) -> Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            sync_tree(&entry.path())?;
        } else if kind.is_file() {
            File::open(entry.path())?.sync_all()?;
        } else {
            return Err(Error::Corruption(
                "checkpoint contains non-regular entry".into(),
            ));
        }
    }
    sync_directory(path)
}
fn sync_directory(path: &Path) -> Result<()> {
    File::open(path)?.sync_all()?;
    Ok(())
}

fn prune_receipts(rocks: &RocksBlobs, cut: Position, distributed: bool) -> Result<bool> {
    use crate::database::entry_key;
    use crate::recovery::{receipt_base, PROTOCOL_BASE, RECEIPT_BASE};
    let head = read_position(rocks)?;
    let base = receipt_base(rocks, head, distributed)?;
    let through = entry_key(cut.index);
    let native = rocks.get(&through)?;
    if cut.index < base || cut.index > head.index || cut.term == 0
        || !native.is_some_and(|v| v.len() == 40 && v[..8] == cut.term.to_be_bytes()) {
        return Err(Error::Corruption("missing checkpoint boundary receipt".into()));
    }
    if base == cut.index {
        return Ok(false);
    }
    let marker = cut.index.to_be_bytes();
    let start = entry_key(0);
    let protocol = [&[0, 10, 1][..], &marker].concat();
    let mut ranges = vec![(&start[..], &through[..])];
    let mut markers = vec![(RECEIPT_BASE, &marker[..])];
    if distributed {
        if rocks.get(&protocol)?.is_none() {
            return Err(Error::Corruption("missing protocol boundary receipt".into()));
        }
        ranges.push((&[0, 10, 1], &protocol));
        markers.push((PROTOCOL_BASE, &marker));
    }
    rocks.native.prune_metadata(crate::layout::META, &ranges, &markers)?;
    Ok(true)
}

fn open_image(
    path: &Path,
    sync_writes: bool,
    block_layout: crate::BlockLayout,
) -> Result<RocksBlobs> {
    Ok(RocksBlobs::open_existing_strict(
        path,
        durability(sync_writes),
        block_layout,
    )?)
}
