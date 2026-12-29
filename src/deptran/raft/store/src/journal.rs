//! Shared local and replicated log format. A durable atomic batch saves entries,
//! hard state and sequence together. Authority is an exact, immutable identity;
//! the ordering driver is independent of that immutable identity.
use crate::{
    base::{self, Base, Op},
    Hard, Identity, Record, SavedState, SnapRef,
};
use std::io;

fn invalid(reason: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.into())
}

// The host treats NotFound while reading required journal files as damage.
// A missing path during preparation of a private journal has no such meaning.
fn creating(error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::NotFound {
        io::Error::other(format!("journal creation: {error}"))
    } else {
        error
    }
}

pub const FORMAT: &[u8] = b"mako-rocks-log/1";
pub const KEY_FORMAT: &[u8] = b"f";
pub const KEY_AUTHORITY: &[u8] = b"a";
/// Opaque ownership of the local application(s), separate from Raft identity.
const KEY_DATABASE: &[u8] = b"d";
/// Opaque application record, including its envelope. Independent of STO.
pub const MAX_PAYLOAD: usize = (32 << 20) + (64 << 10);

/// Identical no-op and application payload encoding for both ordering drivers.
pub fn encode_command(command: Option<&[u8]>) -> Vec<u8> {
    match command {
        None => vec![0],
        Some(bytes) => {
            let mut out = Vec::with_capacity(bytes.len() + 1);
            out.push(1);
            out.extend_from_slice(bytes);
            out
        }
    }
}
pub fn decode_command(bytes: &[u8]) -> Result<Option<&[u8]>, String> {
    if bytes.len() > MAX_PAYLOAD + 1 {
        return Err("log command exceeds limit".into());
    }
    match bytes.split_first() {
        Some((0, [])) => Ok(None),
        Some((1, body)) => Ok(Some(body)),
        _ => Err("invalid log command".into()),
    }
}

/// Storage recognizes the internal configuration tag without interpreting Raft.
/// The host decodes this tag and validates the configuration history.
pub fn validate_command(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > MAX_PAYLOAD + 1 { return Err("log command exceeds limit".into()); }
    match bytes.split_first() {
        Some((2, body)) if !body.is_empty() => Ok(()),
        Some((3, body)) if body.len() == 8 && body != [0; 8] => Ok(()),
        _ => decode_command(bytes).map(|_| ()),
    }
}

/// The actual selector and first range deletion in a single atomic batch.
/// Check this before submitting anything, including for async journals.
#[derive(Clone, Copy, Debug)]
struct CheckpointOrder {
    select: usize,
    trim: usize,
}

fn checkpoint_order(ops: &[Op], cut: &SnapRef) -> Result<CheckpointOrder, String> {
    let select = ops.iter().position(|op| matches!(op,
        Op::Put(key, _) if key == base::KEY_SNAP)).ok_or("missing checkpoint selector")?;
    let trim = ops.iter().position(|op| matches!(op, Op::DeleteRange(..)))
        .ok_or("missing checkpoint range")?;
    if select >= trim
        || ops[select] != Op::Put(base::KEY_SNAP.to_vec(), base::snapshot_bytes(cut))
        || ops[trim] != Op::DeleteRange(base::entry_key(0), base::entry_key(cut.index + 1))
    {
        return Err("checkpoint selector must precede its exact range deletion".into());
    }
    Ok(CheckpointOrder { select, trim })
}

/// Issued only after the persistence barrier and a read of the journal's
/// selector. The caller also binds this result to its validated image file.
#[derive(Debug)]
pub struct SelectedCheckpoint {
    index: u64,
    term: u64,
    image: String,
    order: CheckpointOrder,
}
impl SelectedCheckpoint {
    pub fn index(&self) -> u64 { self.index }
    pub fn names(&self, term: u64, image: &str) -> bool {
        self.term == term && self.image == image
    }
    pub fn select_op(&self) -> usize { self.order.select }
    pub fn trim_op(&self) -> usize { self.order.trim }
}

pub struct Journal {
    base: Box<dyn Base>,
    pub sequence: u64,
    pub state: SavedState<Vec<u8>>,
    failed: bool,
    checkpoint_order: Option<CheckpointOrder>,
}

/// The complete retained range belongs to the lease that read it. Do not
/// repeat the native scan when transferring that lease to the writer.
struct Recovered {
    sequence: u64,
    state: SavedState<Vec<u8>>,
}

impl Recovered {
    fn read(base: &dyn Base, identity: &Identity) -> io::Result<Self> {
        if base.get(base::KEY_HARD)?.is_none_or(|v| v.len() != 18) {
            return Err(invalid("log hard state is missing or malformed"));
        }
        let (sequence, state) = base::load_checked(base, identity, u16::MAX)?;
        validate_state(&state).map_err(invalid)?;
        Ok(Self { sequence, state })
    }
}

impl Journal {
    pub fn create(
        base: Box<dyn Base>,
        identity: &Identity,
        authority: &[u8],
    ) -> Result<Self, String> {
        Self::create_bound(base, identity, authority, None).map_err(|e| e.to_string())
    }
    fn create_bound(
        mut base: Box<dyn Base>,
        identity: &Identity,
        authority: &[u8],
        database: Option<&[u8]>,
    ) -> io::Result<Self> {
        if !base.scan(b"")?.is_empty() {
            return Err(invalid("log is not empty"));
        }
        let initial = Record {
            hard: Some(Hard {
                term: 0,
                vote: u16::MAX,
                commit: 0,
            }),
            ..Record::default()
        };
        let mut ops = vec![
            Op::Put(base::KEY_ID.to_vec(), base::identity_bytes(identity)),
            Op::Put(KEY_FORMAT.to_vec(), FORMAT.to_vec()),
            Op::Put(KEY_AUTHORITY.to_vec(), authority.to_vec()),
        ];
        if let Some(database) = database {
            ops.push(Op::Put(KEY_DATABASE.to_vec(), database.to_vec()));
        }
        base::ops_for(&initial, 0, &mut 0, &mut ops);
        base.persist(&ops)?;
        Self::open_checked(base, identity, authority, None)
    }
    fn database_binding(&self) -> std::io::Result<Option<Vec<u8>>> {
        self.base.get(KEY_DATABASE)
    }
    pub fn open(
        base: Box<dyn Base>,
        identity: &Identity,
        authority: &[u8],
    ) -> Result<Self, String> {
        Self::open_checked(base, identity, authority, None).map_err(|e| e.to_string())
    }

    fn open_checked(
        base: Box<dyn Base>,
        identity: &Identity,
        authority: &[u8],
        checked: Option<Recovered>,
    ) -> io::Result<Self> {
        if base.get(KEY_FORMAT)?.as_deref() != Some(FORMAT)
            || base.get(KEY_AUTHORITY)?.as_deref() != Some(authority)
        {
            return Err(invalid(
                "log format, authority or durability policy mismatch",
            ));
        }
        let Recovered { sequence, state } = match checked {
            Some(saved) => {
                if base.get(base::KEY_ID)? != Some(base::identity_bytes(identity))
                    || base.get(base::KEY_C)?.as_deref() != Some(&saved.sequence.to_le_bytes())
                {
                    return Err(invalid("journal identity or sequence changed during open"));
                }
                saved
            }
            None => Recovered::read(&*base, identity)?,
        };
        Ok(Self {
            base,
            sequence,
            state,
            failed: false,
            checkpoint_order: None,
        })
    }
    pub fn persist(&mut self, record: Record<Vec<u8>>) -> Result<(), String> {
        if self.failed {
            return Err("log requires recovery after an uncertain write".into());
        }
        validate_record(&self.state, &record)?;
        let sequence = self
            .sequence
            .checked_add(1)
            .ok_or("log sequence exhausted")?;
        let mut top = self.state.last();
        let mut ops = Vec::new();
        base::ops_for(&record, sequence, &mut top, &mut ops);
        let order = record.snapshot.as_ref().map(|cut| checkpoint_order(&ops, cut)).transpose()?;
        if let Err(error) = self.base.persist(&ops) {
            self.failed = true;
            return Err(error.to_string());
        }
        // Validation precedes persistence. No validation failure can expose a
        // partially updated in-memory authority after the batch is saved.
        self.state.apply(record)?;
        if order.is_some() {
            self.checkpoint_order = order;
        }
        self.sequence = sequence;
        Ok(())
    }
    /// Explicit offline recovery enrollment. A single set membership bit
    /// for the digest of each descriptor actually issued by this journal.
    /// This namespace is never scanned during open or ordinary checkpointing.
    pub fn enroll(&mut self, descriptor: [u8; 32]) -> Result<(), String> {
        if self.failed { return Err("failed journal".into()); }
        let key = [b"r".as_slice(), &descriptor].concat();
        if self.base.get(&key).map_err(|e| e.to_string())?.as_deref() == Some(&[1]) {
            return Ok(());
        }
        self.base.persist(&[Op::Put(key, vec![1])]).map_err(|e| e.to_string())
    }

    /// Copy exact durable authority and the retained suffix into a fresh,
    /// exclusively owned journal with the same identity. Offline conversion
    /// uses logical key/value copying, never copies live RocksDB SST/WAL files.
    pub fn copy_to(&self, destination: &mut Self) -> Result<(), String> {
        if self.failed || destination.failed || destination.sequence != 0 {
            return Err("journal copy requires a sound source and fresh destination".into());
        }
        for key in [base::KEY_ID, KEY_FORMAT, KEY_AUTHORITY] {
            if self.base.get(key).map_err(|e|e.to_string())? != destination.base.get(key).map_err(|e|e.to_string())? {
                return Err("journal copy authority differs".into());
            }
        }
        let mut ops: Vec<Op> = destination.base.scan(b"").map_err(|e|e.to_string())?
            .into_iter().map(|(key,_)| {let mut end=key.clone();end.push(0);Op::DeleteRange(key,end)}).collect();
        ops.extend(self.base.scan(b"").map_err(|e|e.to_string())?.into_iter().map(|(key,value)|Op::Put(key,value)));
        if let Err(error) = destination.base.persist(&ops).and_then(|()|destination.base.flush()) {
            destination.failed = true; return Err(error.to_string());
        }
        destination.sequence = self.sequence;
        destination.state = self.state.clone();
        Ok(())
    }
    pub fn flush(&mut self) -> Result<(), String> {
        self.barrier(false)
    }
    pub fn checkpoint_barrier(&mut self) -> Result<SelectedCheckpoint, String> {
        let order = self.checkpoint_order.ok_or("journal has not selected a checkpoint")?;
        self.barrier(true)?;
        let result = self.read_selection(order);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn read_selection(&self, order: CheckpointOrder) -> Result<SelectedCheckpoint, String> {
        let bytes = self.base.get(base::KEY_SNAP).map_err(|e| e.to_string())?;
        let saved = base::decode_header(None, bytes, u16::MAX)?;
        if saved.snap_index != self.state.snap_index || saved.snap_term != self.state.snap_term
            || saved.image != self.state.image {
            return Err("journal checkpoint selector changed at publication".into());
        }
        Ok(SelectedCheckpoint {
            index: saved.snap_index,
            term: saved.snap_term,
            image: saved.image.ok_or("journal checkpoint image missing")?,
            order,
        })
    }
    fn barrier(&mut self, checkpoint: bool) -> Result<(), String> {
        if self.failed {
            return Err("journal requires recovery after an uncertain write".into());
        }
        let result = if checkpoint { self.base.checkpoint_barrier() } else { self.base.flush() };
        result.map_err(|e| {
            self.failed = true;
            e.to_string()
        })
    }
}
fn validate_state(state: &SavedState<Vec<u8>>) -> Result<(), String> {
    let last = state
        .snap_index
        .checked_add(state.entries.len() as u64)
        .ok_or("log index overflow")?;
    if state.snap_index == u64::MAX
        || state.hard.commit < state.snap_index
        || state.hard.commit > last
        || state.snap_term > state.hard.term
        || state
            .entries
            .iter()
            .any(|(term, _)| *term > state.hard.term)
    {
        return Err("log has invalid committed prefix or term".into());
    }
    for (_, bytes) in &state.entries {
        validate_command(bytes)?;
    }
    Ok(())
}
fn validate_record(state: &SavedState<Vec<u8>>, record: &Record<Vec<u8>>) -> Result<(), String> {
    let hard = record.hard.unwrap_or(state.hard);
    let (snap, last) = if let Some(s) = &record.snapshot {
        if s.index < state.snap_index
            || s.index == u64::MAX
            || s.term > hard.term
            || s.image.is_none()
            || (s.keep && s.index > state.last())
            || (!s.keep && s.index < state.hard.commit)
        {
            return Err("invalid log snapshot".into());
        }
        (s.index, if s.keep { state.last() } else { s.index })
    } else {
        (state.snap_index, state.last())
    };
    let next_last = if let Some(from) = record.replace_from {
        if from <= snap || from > last.checked_add(1).ok_or("log index exhausted")? {
            return Err("log replacement leaves a gap".into());
        }
        // A replacement may repeat committed bytes, but cannot overwrite them.
        for index in from..=state.hard.commit {
            let old = state.entries.get((index - state.snap_index - 1) as usize);
            let new = record.entries.get((index - from) as usize);
            if old != new {
                return Err("log replacement changes committed history".into());
            }
        }
        from.checked_add(record.entries.len() as u64)
            .and_then(|n| n.checked_sub(1))
            .ok_or("log index exhausted")?
    } else {
        if !record.entries.is_empty() {
            return Err("entries lack replacement index".into());
        }
        last
    };
    if hard.term < state.hard.term
        || hard.commit < state.hard.commit
        || hard.commit < snap
        || hard.commit > next_last
    {
        return Err("log authority regressed or exceeds stored entries".into());
    }
    for (term, bytes) in &record.entries {
        if *term > hard.term {
            return Err("entry term exceeds authority".into());
        }
        validate_command(bytes)?;
    }
    Ok(())
}

#[cfg(feature = "rocksdb")]
mod placement;
#[cfg(feature = "rocksdb")]
mod staging;
#[cfg(feature = "rocksdb")]
pub use placement::JournalPlacement;
#[cfg(feature = "rocksdb")]
mod inspection;
#[cfg(feature = "rocksdb")]
pub use inspection::{Binding, Inspection};

/// The physical store owns its directory lock through every append and replay.
#[cfg(feature = "rocksdb")]
pub struct RocksLog {
    pub journal: Journal,
    _lock: std::fs::File,
}
#[cfg(feature = "rocksdb")]
impl RocksLog {
    pub fn open(
        path: &std::path::Path,
        identity: Identity,
        authority: &[u8],
        create: bool,
        sync: bool,
    ) -> Result<Self, String> {
        Self::open_resolved(path, create, sync, |_| Ok((identity, authority.to_vec())))
    }
    pub fn open_with_placement(
        path: &std::path::Path,
        identity: Identity,
        authority: &[u8],
        create: bool,
        sync: bool,
        placement: &JournalPlacement,
    ) -> Result<Self, String> {
        Self::open_resolved_with_placement(path, create, sync, placement, |_| {
            Ok((identity, authority.to_vec()))
        })
    }
    /// Resolve immutable authority under the directory lock. On reopen the
    /// resolver may recover bootstrap metadata but must validate caller identity.
    /// The resulting authority must exactly match the saved bytes.
    pub fn open_resolved(
        path: &std::path::Path,
        create: bool,
        sync: bool,
        resolve: impl FnMut(Option<&[u8]>) -> Result<(Identity, Vec<u8>), String>,
    ) -> Result<Self, String> {
        Self::open_resolved_with_placement(path, create, sync, &JournalPlacement::Local, resolve)
    }

    pub fn open_resolved_with_placement(
        path: &std::path::Path,
        create: bool,
        sync: bool,
        placement: &JournalPlacement,
        resolve: impl FnMut(Option<&[u8]>) -> Result<(Identity, Vec<u8>), String>,
    ) -> Result<Self, String> {
        Self::open_bound(path, create, sync, placement, None, resolve).map_err(|e| e.to_string())
    }

    pub fn open_bound(
        path: &std::path::Path,
        create: bool,
        sync: bool,
        placement: &JournalPlacement,
        binding: Option<Binding>,
        resolve: impl FnMut(Option<&[u8]>) -> Result<(Identity, Vec<u8>), String>,
    ) -> io::Result<Self> {
        Self::open_inner(path, create, sync, placement, binding, false, resolve)
    }

    /// Offline conversion may read either kind of authority, without
    /// creating anything or authorizing a live driver.
    pub fn open_offline(
        path: &std::path::Path,
        sync: bool,
        placement: &JournalPlacement,
        resolve: impl FnMut(Option<&[u8]>) -> Result<(Identity, Vec<u8>), String>,
    ) -> io::Result<Self> {
        Self::open_inner(
            path,
            false,
            sync,
            &placement.existing_only(),
            None,
            true,
            resolve,
        )
    }

    fn open_inner(
        path: &std::path::Path,
        create: bool,
        sync: bool,
        placement: &JournalPlacement,
        binding: Option<Binding>,
        offline: bool,
        mut resolve: impl FnMut(Option<&[u8]>) -> Result<(Identity, Vec<u8>), String>,
    ) -> io::Result<Self> {
        use crate::base::Base;
        use crate::crash::crash_point;
        use std::fs;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new("."));
        if create {
            fs::create_dir_all(parent).map_err(creating)?;
            crash_point("bootstrap.parent");
        }
        let name = path
            .file_name()
            .ok_or_else(|| invalid("log needs a directory name"))?
            .to_string_lossy();
        let (lock, database, checked) = inspection::acquire(path, binding)?;
        if path.join("wal").try_exists()? {
            return Err(invalid("legacy segmented WAL requires offline format conversion; existing data was retained"));
        }
        placement.preflight(path, create, sync)?;
        let policy = inspection::policy(sync);
        if !path.try_exists()? {
            if !create {
                return Err(invalid("log missing; creation must be explicit"));
            }
            crash_point("bootstrap.lock");
            let (identity, mut authority) = resolve(None).map_err(io::Error::other)?;
            authority.extend_from_slice(policy);
            let side = staging::claim(parent, &name, database.as_deref()).map_err(creating)?;
            crash_point("bootstrap.staging");
            fs::create_dir(side.join("images")).map_err(creating)?;
            crash_point("bootstrap.images");
            let fresh = placement.fresh().map_err(creating)?;
            {
                let base =
                    crate::rocks::RocksBase::placed_journal(&side.join("base"), true, sync, &fresh)
                        .map_err(creating)?;
                staging::pin_base(&side).map_err(creating)?;
                crash_point("bootstrap.base");
                let mut journal = Journal::create_bound(
                    Box::new(base),
                    &identity,
                    &authority,
                    database.as_deref(),
                )
                .map_err(creating)?;
                crash_point("bootstrap.header");
                // Creation always persists the format/identity, including in
                // explicitly weak async mode, before publishing the directory.
                journal.flush().map_err(io::Error::other)?;
                crash_point("bootstrap.flushed");
            }
            fresh.publish(&side).map_err(creating)?;
            crash_point("bootstrap.format");
            fs::File::open(&side)
                .and_then(|f| f.sync_all())
                .map_err(creating)?;
            crash_point("bootstrap.staged");
            staging::publish(&side, path).map_err(creating)?;
            crash_point("bootstrap.renamed");
        }
        // Complete interrupted publication on reopen. A FORMAT rename may
        // already be visible after a crash but still need its directory
        // synced before the first remote table reference can be installed.
        for ancestor in path.ancestors() {
            let p = if ancestor.as_os_str().is_empty() {
                std::path::Path::new(".")
            } else {
                ancestor
            };
            fs::File::open(p).and_then(|f| f.sync_all())?;
            crash_point("bootstrap.directory");
        }
        let mut open = |bound: &JournalPlacement, checked| -> io::Result<Journal> {
            let base =
                crate::rocks::RocksBase::placed_journal(&path.join("base"), false, sync, bound)?;
            let saved = base
                .get(KEY_AUTHORITY)?
                .ok_or_else(|| invalid("missing log authority"))?;
            let saved = saved
                .strip_suffix(policy)
                .ok_or_else(|| invalid("log durability policy mismatch"))?;
            let (identity, mut authority) = resolve(Some(saved)).map_err(invalid)?;
            authority.extend_from_slice(policy);
            let journal = Journal::open_checked(Box::new(base), &identity, &authority, checked)?;
            if !offline && journal.database_binding()? != database {
                return Err(invalid("journal database binding changed during open"));
            }
            if create && journal.sequence != 0 {
                return Err(invalid(
                    "log already contains records; reopen without create",
                ));
            }
            Ok(journal)
        };
        let bound = placement.resolve(path)?;
        // The same lease protects this read and the writable open. A live
        // caller with no data authority may only reopen a genuinely unbound
        // journal (e.g. a manager), including at sequence zero.
        if !offline && database.is_none() {
            let base = crate::rocks::RocksBase::inspect_journal(&path.join("base"), sync, &bound)?;
            if base.get(KEY_DATABASE)?.is_some() {
                return Err(invalid(
                    "bound journal requires a successful data startup plan",
                ));
            }
        }
        let journal = open(&bound, checked)?;
        crash_point("bootstrap.opened");
        #[cfg(feature = "s3-sim")]
        let journal = if matches!(bound, JournalPlacement::Local)
            && matches!(placement, JournalPlacement::Simulation(_))
        {
            // Only a healthy, stopped, correctly identified local journal can
            // opt in. Its native ID and all current SSTs stay in place.
            let checked = Recovered {
                sequence: journal.sequence,
                state: journal.state,
            };
            drop(journal.base);
            let fresh = placement.fresh()?;
            let JournalPlacement::Simulation(scope) = &fresh else {
                unreachable!()
            };
            scope.probe_journal()?;
            fresh.publish(path)?;
            open(&fresh, Some(checked))?
        } else {
            journal
        };
        Ok(Self {
            journal,
            _lock: lock,
        })
    }
}

#[cfg(test)]
mod checkpoint_tests {
    use super::*;

    #[test]
    fn the_atomic_batch_cannot_delete_before_selecting_the_image() {
        let cut = SnapRef { index: 2, term: 1, image: Some("2-1.img".into()), keep: true };
        let rec = Record { snapshot: Some(cut.clone()), ..Record::default() };
        let mut ops = Vec::new();
        base::ops_for(&rec, 7, &mut 4, &mut ops);
        let order = checkpoint_order(&ops, &cut).unwrap();
        let mut reversed = ops.clone();
        reversed.swap(order.select, order.trim);
        assert!(checkpoint_order(&reversed, &cut).is_err());
        ops[order.trim] = Op::DeleteRange(base::entry_key(0), base::entry_key(4));
        assert!(checkpoint_order(&ops, &cut).is_err());
    }
}
