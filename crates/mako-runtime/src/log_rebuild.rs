//! Explicit recovery of a stopped shard from its own journal. This path never
//! creates an authority or starts a listener. Ordinary startup stays strict.
use super::*;
use crate::node::{Config, EngineConfig};
use raft_host::offline;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
};

/// Save this descriptor outside the working directory and the journal being
/// recovered. It is scoped to one local journal or one specific Raft replica.
/// A digest of the original data cannot substitute for an actual checkpoint.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryIdentity {
    version: u32,
    owner: u32,
    group: u64,
    replica: Option<u16>,
    schema: [u8; 32],
    seed: [u8; 32],
    database: [u8; 32],
    journal: [u8; 32],
    floor: Position,
    prefix: [u8; 32],
}

pub(super) struct Source {
    owner: u32,
    replica: Option<u16>,
    directory: PathBuf,
}

impl Source {
    pub(super) fn new(mode: &Mode, owner: u32) -> Self {
        match mode {
            Mode::Local(c) => Self {
                owner,
                replica: None,
                directory: c.directory.clone(),
            },
            Mode::Raft(c) => Self {
                owner,
                replica: Some(c.node),
                directory: c.directory.clone(),
            },
        }
    }
    fn capture(
        &self,
        group: u64,
        schema: &[u8],
        seed: [u8; 32],
        database: [u8; 32],
        floor: Position,
        index: &Index,
    ) -> Result<RecoveryIdentity> {
        Ok(RecoveryIdentity {
            version: 1,
            owner: self.owner,
            group,
            replica: self.replica,
            schema: Sha256::digest(schema).into(),
            seed,
            database,
            journal: self.history()?,
            floor,
            prefix: prefix(index, floor)?,
        })
    }
    fn history(&self) -> Result<[u8; 32]> {
        journal_identity(&self.directory)
    }
}

pub(super) fn journal_identity(directory: &Path) -> Result<[u8; 32]> {
    raft_host::journal_identity(directory).map_err(ownership::journal_error)
}

fn hash_prefix(
    floor: Position,
    receipts: impl Iterator<Item = Result<(Position, [u8; 32])>>,
) -> Result<[u8; 32]> {
    let mut digest = Sha256::new();
    let mut last = Position::default();
    for receipt in receipts {
        let (position, fingerprint) = receipt?;
        if last.index.checked_add(1) != Some(position.index) {
            return Err(ownership::corrupt("incomplete application recovery prefix"));
        }
        digest.update(position.index.to_be_bytes());
        digest.update(position.term.to_be_bytes());
        digest.update(fingerprint);
        last = position;
    }
    if floor.index == 0 || last != floor {
        return Err(ownership::corrupt(
            "application does not cover recovery identity",
        ));
    }
    Ok(digest.finalize().into())
}

pub(super) fn prefix(index: &Index, floor: Position) -> Result<[u8; 32]> {
    hash_prefix(
        floor,
        index
            .fingerprints
            .range(..=floor.index)
            .map(|(&index, &(term, fingerprint))| Ok((Position { index, term }, fingerprint))),
    )
}

/// An offline token carries a prefix digest instead of a live data head.
/// Check it against the immutable checkpoint and the retained commands before
/// acquiring a writer or creating a recovery destination.
fn verify_source(
    journal: &raft_host::JournalInspection,
    token: &RecoveryIdentity,
    schema: &[u8],
) -> Result<()> {
    if journal.group() != token.group {
        return Err(ownership::corrupt("rebuild group differs from journal"));
    }
    if journal.committed_index() < token.floor.index {
        return Err(ownership::corrupt("journal behind recovery identity"));
    }
    let (cut, path) = journal
        .checkpoint()
        .ok_or_else(|| ownership::corrupt("rebuild requires a published covering checkpoint"))?;
    let image = ownership::checkpoint(path, token.owner, true, cut, schema, None)?;
    let mut previous = [0; 32];
    let digest = hash_prefix(
        token.floor,
        (1..=token.floor.index).map(|index| {
            let (position, fingerprint) = if index <= cut.index {
                let (term, digest) = ownership::receipt(&image, index)?;
                (Position { index, term }, digest)
            } else {
                let (position, entry) = journal.command(index).map_err(ownership::journal_error)?;
                (position, entry.fingerprint(position, previous))
            };
            previous = fingerprint;
            Ok((position, fingerprint))
        }),
    )?;
    if digest != token.prefix
        || image.initial_state_id().map_err(ownership::data_error)? != token.seed
    {
        return Err(ownership::corrupt(
            "journal history mismatch at recovery identity",
        ));
    }
    Ok(())
}

impl<C: Into<Mode>> Log<C> {
    /// Explicitly take a covering checkpoint and enroll the live application
    /// and journal pair. Persist the returned descriptor before deleting data.
    pub fn recovery_identity(&self) -> Result<RecoveryIdentity> {
        self.health()?;
        let binding = self
            .binding
            .get()
            .ok_or_else(|| storage("log not started"))?;
        let source = match &binding.scope {
            Scope::Single(source) => source,
            #[cfg(feature = "rocksdb-engine")]
            Scope::Database(_) => return Err(storage("rebuild needs the complete database group")),
        };
        let state = &binding.state;
        if !state.durable_transactions {
            return Err(storage("rebuild requires synchronous persistence"));
        }
        let cut = self.checkpoint()?;
        let seed = state.persistent.initial_state_id().map_err(engine)?;
        let database = state.persistent.database_id().map_err(engine)?;
        let index = state.index.lock();
        source.capture(
            binding.host.status().group,
            &state.identity,
            seed,
            database,
            cut,
            &index,
        )
    }
}

fn mode(config: &Config, seed: [u8; 32]) -> Result<Mode> {
    let mut mode = config.log_mode()?;
    match &mut mode {
        Mode::Local(c) if c.sync_writes => {
            c.create = false;
            c.initial_state = seed;
        }
        Mode::Raft(c) if c.sync_writes => {
            c.create = false;
            c.initial_state = seed;
        }
        _ => return Err(storage("rebuild requires exactly one synchronous journal")),
    }
    Ok(mode)
}

fn open_log(
    mode: Mode,
    placement: &JournalPlacement,
    inspection: raft_host::JournalInspection,
) -> Result<offline::Log> {
    let mode = match mode {
        Mode::Local(c) => offline::Mode::Local(c),
        Mode::Raft(c) => offline::Mode::Replicated(c),
    };
    let log = offline::Log::open_bound(mode, placement, Some(inspection))
        .map_err(ownership::journal_error)?;
    if log.checkpoint_position().is_none_or(|p| p.index == 0) {
        return Err(storage("rebuild requires a published covering checkpoint"));
    }
    Ok(log)
}

/// Explicitly enroll an existing, stopped local working store. The caller must
/// first take a checkpoint and leave the working store caught up. Enrollment
/// verifies the source against an independent reconstruction before returning.
pub fn recovery_identity(config: &Config) -> Result<RecoveryIdentity> {
    recovery_identity_with_placement(config, sto_rocksdb::Placement::Local)
}

/// Enroll a stopped shard with an explicit working-store placement. The
/// placement must already be scoped to this owner and replica. Recovery
/// always verifies the independent local journal in a fresh local database.
pub fn recovery_identity_with_placement(
    config: &Config,
    placement: sto_rocksdb::Placement,
) -> Result<RecoveryIdentity> {
    recovery_identity_with_placements(config, placement, &JournalPlacement::Local)
}

/// Enroll a stopped application and journal pair. Both placements must
/// identify this replica. Verification always builds a private local image.
pub fn recovery_identity_with_placements(
    config: &Config,
    placement: sto_rocksdb::Placement,
    journal_placement: &JournalPlacement,
) -> Result<RecoveryIdentity> {
    let schema = config.schema()?;
    let identity = config.storage_identity()?;
    // Check before opening RocksDB. A native open can recreate a missing
    // IDENTITY, and enrollment must never bless that as the original history.
    let mut mode = mode(config, [0; 32])?;
    let source = Source::new(&mode, config.owner);
    let root = &source.directory;
    let data = match &config.engine {
        EngineConfig::RocksDb { directory, .. } => directory.clone(),
        EngineConfig::Masstree => root.with_file_name("data"),
    };
    if !sto_rocksdb::control_path(&data)
        .join("CURRENT")
        .try_exists()
        .map_err(storage)?
        || (matches!(placement, sto_rocksdb::Placement::Local)
            && !data.join("CURRENT").try_exists().map_err(storage)?)
    {
        return Err(storage("enrollment requires the original working database"));
    }
    let data_path = data.clone();
    let open = ownership::inspect(
        ownership::Request::Enrollment(&mut mode),
        &journal_placement.existing_only(),
        &data,
        &placement,
        config.owner,
        &schema,
        &identity,
    )?;
    let (data, journal) = open.existing()?;
    let p = data.evidence.position().map_err(ownership::data_error)?;
    if p.index != journal.committed_index() {
        return Err(storage("enrollment requires fully applied committed state"));
    }
    let floor = Position {
        index: p.index,
        term: p.term,
    };
    let index = Index::from_metadata(
        data.evidence
            .checkpoint_metadata()
            .map_err(ownership::data_error)?,
        crate::application::Position::from(floor).into(),
        config.owner,
        true,
    )
    .map_err(ownership::corrupt)?;
    index.check_history(data.evidence.history_mark())?;
    let token = source.capture(
        journal.group(),
        &identity,
        data.evidence
            .initial_state_id()
            .map_err(ownership::data_error)?,
        data.evidence.database_id().map_err(ownership::data_error)?,
        floor,
        &index,
    )?;
    verify_source(&journal, &token, &identity)?;
    let db = data
        .reopen(Some(&config.native_tables()?))
        .map_err(ownership::data_error)?;
    if db
        .distributed_identity()
        .map_err(ownership::data_error)?
        .as_deref()
        != Some(&identity)
    {
        return Err(ownership::corrupt("enrollment schema mismatch"));
    }
    let log = open_log(mode, journal_placement, journal)?;
    let committed = log.committed();
    let applied = db.applied().map_err(ownership::data_error)?;
    if (applied.index, applied.term) != (committed.index, committed.term) {
        return Err(storage("enrollment requires fully applied committed state"));
    }
    if token.journal != source.history()?
        || token.floor != committed
        || token.seed != db.initial_state_id().map_err(ownership::data_error)?
        || token.database != db.database_id().map_err(ownership::data_error)?
    {
        return Err(ownership::corrupt(
            "journal identity changed during enrollment",
        ));
    }
    let stage = Stage::new(root.parent().ok_or_else(|| storage("invalid log path"))?)?;
    restore(
        &stage.0.join("verify"),
        &data_path,
        &log,
        &token,
        config,
        schema,
        journal_placement,
    )?;
    Ok(token)
}

fn restore(
    data: &Path,
    destination: &Path,
    log: &offline::Log,
    token: &RecoveryIdentity,
    config: &Config,
    schema: Arc<Schema>,
    journal_placement: &JournalPlacement,
) -> Result<()> {
    // A private, never-started driver satisfies Store's trait contract. Only
    // the locked offline log below may feed commands to this state machine.
    let native =
        sto_rocksdb::Database::create_for_rebuild(data, config.owner.into(), None, token.database)
            .map_err(ownership::data_error)?;
    let first = log
        .founding(
            journal_placement,
            destination.parent().unwrap_or(Path::new(".")),
            ownership::single_settings(config.owner, &schema, &config.storage_identity()?)?,
        )
        .map_err(ownership::journal_error)?;
    native
        .bind_creation(&first.encode().map_err(ownership::journal_error)?)
        .map_err(ownership::data_error)?;
    let db = mako_storage_rocksdb::wrap_database(native).map_err(engine)?;
    let persistent = db.persistent().ok_or_else(|| storage("missing database"))?;
    let store = Store::with_engine(
        config.owner,
        config.migration,
        LocalLog::new(Duration::from_secs(1))?,
        db,
    )?;
    let state = State::prepare(
        &store,
        schema,
        config.storage_identity()?,
        persistent,
        Default::default(),
        false,
        Default::default(),
    )?;
    cut("staging");
    let committed = log.recover(&*state).map_err(ownership::host_error)?;
    state.flush()?;
    let durable = state.persistent.position().map_err(engine)?;
    if state.position()? != committed
        || (durable.index, durable.term) != (committed.index, committed.term)
        || state.persistent.initial_state_id().map_err(engine)? != token.seed
        || prefix(&state.index.lock(), token.floor)? != token.prefix
    {
        return Err(ownership::corrupt(
            "recovered state differs from trusted history",
        ));
    }
    state
        .persistent
        .complete_bootstrap(token.journal)
        .map_err(engine)?;
    cut("replay");
    // A successful replay in the process that built the image does not prove
    // a strict, cold reopen. Drop all workers and reopen before publication.
    drop(state);
    drop(store);
    let check = sto_rocksdb::Database::open_distributed_with_tables(
        data,
        config.owner.into(),
        true,
        &config.native_tables()?,
    )
    .map_err(ownership::data_error)?;
    let applied = check.applied().map_err(ownership::data_error)?;
    if (applied.index, applied.term) != (committed.index, committed.term)
        || check
            .distributed_identity()
            .map_err(ownership::data_error)?
            .as_deref()
            != Some(&config.storage_identity()?)
        || check.initial_state_id().map_err(ownership::data_error)? != token.seed
        || check.database_id().map_err(ownership::data_error)? != token.database
    {
        return Err(ownership::corrupt(
            "strict reopen of recovered database failed",
        ));
    }
    let index = Index::from_metadata(
        check
            .distributed_metadata()
            .map_err(ownership::data_error)?,
        crate::application::Position::from(committed).into(),
        config.owner,
        true,
    )
    .map_err(ownership::corrupt)?;
    index.check_history(check.history_mark())?;
    if prefix(&index, token.floor)? != token.prefix {
        return Err(ownership::corrupt(
            "reopened database differs from trusted history",
        ));
    }
    Ok(())
}

pub(super) struct Stage(pub(super) PathBuf);
impl Stage {
    pub(super) fn new(parent: &Path) -> Result<Self> {
        let mut nonce = [0; 16];
        File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(&mut nonce))
            .map_err(storage)?;
        let root = parent.join(format!(".mako-rebuild-{:032x}", u128::from_be_bytes(nonce)));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .map_err(storage)?;
        Ok(Self(root))
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn sync(path: &Path) -> Result<()> {
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(storage)
}
fn lock(root: &Path) -> Result<File> {
    sto_rocksdb::recovery::lock_controller(root).map_err(ownership::data_error)
}

// The receipt is only for retries of an untouched closed image. Once an
// ordinary open or a partial import has changed it, use a fresh destination.
fn sealed_generation(root: &Path) -> Result<(String, [u8; 32])> {
    let name = fs::read_to_string(root.join("CURRENT")).map_err(ownership::journal_error)?;
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err(ownership::corrupt("invalid rebuilt generation"));
    }
    let image = root.join(&name);
    if !image
        .symlink_metadata()
        .map_err(ownership::journal_error)?
        .is_dir()
        || !fs::metadata(image.join("CURRENT"))
            .map_err(ownership::journal_error)?
            .is_file()
    {
        return Err(ownership::corrupt("rebuilt generation missing"));
    }
    let mut entries = fs::read_dir(&image)
        .map_err(ownership::journal_error)?
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(ownership::journal_error)?;
    entries.sort_by_key(|e| e.file_name());
    let mut digest = Sha256::new();
    for entry in entries {
        if !entry
            .file_type()
            .map_err(ownership::journal_error)?
            .is_file()
        {
            return Err(ownership::corrupt("unexpected entry in native database"));
        }
        let filename = entry.file_name();
        digest.update((filename.len() as u64).to_be_bytes());
        digest.update(filename.as_encoded_bytes());
        let mut file = File::open(entry.path()).map_err(ownership::journal_error)?;
        digest.update(
            file.metadata()
                .map_err(ownership::journal_error)?
                .len()
                .to_be_bytes(),
        );
        std::io::copy(&mut file, &mut digest).map_err(ownership::journal_error)?;
        file.sync_all().map_err(ownership::journal_error)?;
    }
    sync(&image)?;
    Ok((name, digest.finalize().into()))
}

/// Restore a fresh local generation. The configured engine path is never
/// opened, so the original application directory can be completely absent.
/// The destination parent must exist. Ordinary opens retain their strict
/// missing-data checks. A retry may finish a previously published selector.
pub fn rebuild(config: &Config, token: &RecoveryIdentity, destination: &Path) -> Result<Position> {
    rebuild_with(config, token, destination, |_, _| Ok(()))
}

/// As `rebuild`, then call the importer with a closed, verified native
/// generation under the destination and source journal locks. A failed
/// importer may retry with the same destination only if it left the closed
/// generation untouched. Otherwise use a fresh recovery destination.
pub fn rebuild_with(
    config: &Config,
    token: &RecoveryIdentity,
    destination: &Path,
    importer: impl FnOnce(&Path, Position) -> Result<()>,
) -> Result<Position> {
    rebuild_with_journal(
        config,
        token,
        destination,
        &JournalPlacement::Local,
        importer,
    )
}

/// Reconstruct the application while keeping its original journal and
/// placement. The optional import step may choose a different data placement.
pub fn rebuild_with_journal(
    config: &Config,
    token: &RecoveryIdentity,
    destination: &Path,
    journal_placement: &JournalPlacement,
    importer: impl FnOnce(&Path, Position) -> Result<()>,
) -> Result<Position> {
    let schema = config.schema()?;
    let mut mode = mode(config, token.seed)?;
    let source = Source::new(&mode, config.owner);
    if token.version != 1
        || token.owner != config.owner
        || token.replica != source.replica
        || token.schema != <[u8; 32]>::from(Sha256::digest(config.storage_identity()?))
        || source.history()? != token.journal
    {
        return Err(ownership::corrupt("rebuild authority or schema mismatch"));
    }
    let journal = ownership::inspect_journal(
        &mut mode,
        &journal_placement.existing_only(),
        token.seed,
        &token.database,
    )?;
    verify_source(&journal, token, &config.storage_identity()?)?;
    let log = open_log(mode, journal_placement, journal)?;
    let committed = log.committed();
    if source.history()? != token.journal || committed.index < token.floor.index {
        return Err(ownership::corrupt(
            "journal changed or behind recovery identity",
        ));
    }
    let destination = std::path::absolute(destination).map_err(storage)?;
    let name = destination
        .file_name()
        .ok_or_else(|| storage("invalid recovery destination"))?;
    let parent = destination
        .parent()
        .ok_or_else(|| storage("missing destination parent"))?;
    if parent
        .canonicalize()
        .map_err(storage)?
        .starts_with(source.directory.canonicalize().map_err(storage)?)
    {
        return Err(storage("working database cannot be inside journal"));
    }
    let root = sto_rocksdb::control_path(&destination);
    const RECEIPT: &str = "MAKO-REBUILT";
    let (_lock, generation) = if root.try_exists().map_err(storage)? {
        // Finish an interrupted publication only for the identical operation.
        if !root.symlink_metadata().map_err(storage)?.is_dir() {
            return Err(ownership::corrupt("invalid destination control directory"));
        }
        let lock = lock(&root)?;
        let marker = fs::read(root.join(RECEIPT)).map_err(ownership::journal_error)?;
        let seal = sealed_generation(&root)?;
        if marker != wire::encode(&(token, committed, &seal))? {
            return Err(ownership::corrupt("destination is not this rebuild"));
        }
        log.verify_checkpoint().map_err(ownership::host_error)?;
        (lock, seal.0)
    } else {
        if destination.symlink_metadata().is_ok() {
            return Err(storage("rebuild requires a fresh destination"));
        }
        let stage = Stage::new(parent)?;
        let data = stage.0.join(name);
        let staged = sto_rocksdb::control_path(&data);
        restore(
            &data,
            &destination,
            &log,
            token,
            config,
            schema,
            journal_placement,
        )?;
        let lock = lock(&staged)?;
        let seal = sealed_generation(&staged)?;
        let marker = wire::encode(&(token, committed, &seal))?;
        let mut receipt = File::create_new(staged.join(RECEIPT)).map_err(storage)?;
        receipt
            .write_all(&marker)
            .and_then(|()| receipt.sync_all())
            .map_err(storage)?;
        sync(&staged)?;
        // Publish the whole controller with its durable CURRENT and held LOCK.
        fs::rename(&staged, &root).map_err(storage)?;
        sync(parent)?;
        cut("selector");
        (lock, seal.0)
    };
    let image = root.join(&generation);
    let target = Path::new(root.file_name().unwrap()).join(generation);
    match fs::read_link(&destination) {
        Ok(existing) if existing == target => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::os::unix::fs::symlink(&target, &destination).map_err(storage)?;
        }
        _ => return Err(storage("foreign destination link")),
    }
    sync(parent)?;
    cut("link");
    importer(&image, committed)?;
    Ok(committed)
}

fn cut(point: &str) {
    #[cfg(feature = "test-hooks")]
    if std::env::var("MAKO_REBUILD_CRASH").as_deref() == Ok(point) {
        // Wait for SIGKILL. process::exit would run C++ teardown concurrently
        // with the active native workers, which isn't a crash simulation.
        let root = std::env::var_os("MAKO_REBUILD_TEST_ROOT").expect("missing test root");
        fs::write(Path::new(&root).join("ready"), point).expect("notify rebuild crash fixture");
        loop {
            std::thread::park();
        }
    }
    #[cfg(not(feature = "test-hooks"))]
    let _ = point;
}
