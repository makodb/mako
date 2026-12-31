//! Shared local and replicated log format. One atomic WAL batch saves entries,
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
fn descriptor_key(descriptor: &[u8; 32]) -> Vec<u8> {
    [b"r".as_slice(), descriptor].concat()
}

/// Only the domain-separated descriptor of the selected checkpoint is
/// replaceable. Recovery enrollments are independent of this marker.
#[derive(Default)]
pub struct CheckpointMarkers {
    pub previous: Option<[u8; 32]>,
    pub selected: Option<[u8; 32]>,
}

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
    /// Replicated writers own a dense suffix. Direct writers keep just
    /// this header and use view() for indexed reads and suffix iteration.
    pub state: SavedState<Vec<u8>>,
    streamed_last: Option<u64>,
    failed: bool,
    checkpoint_order: Option<CheckpointOrder>,
}

/// Both kinds of readers see exactly the same indices under their lease.
/// A disk row owns its RocksDB value only until its consumer advances.
pub struct Entry<'a> {
    pub index: u64,
    pub term: u64,
    bytes: std::borrow::Cow<'a, [u8]>,
}
impl Entry<'_> {
    pub fn command(&self) -> &[u8] {
        match &self.bytes {
            std::borrow::Cow::Borrowed(raw) => raw,
            std::borrow::Cow::Owned(row) => &row[8..],
        }
    }
}
#[derive(Clone, Copy)]
pub struct View<'a> {
    pub state: &'a SavedState<Vec<u8>>,
    base: &'a dyn Base,
    streamed_last: Option<u64>,
}

impl<'a> View<'a> {
    pub fn last(self) -> u64 {
        self.streamed_last.unwrap_or_else(|| self.state.last())
    }

    pub fn streamed(self) -> bool {
        self.streamed_last.is_some()
    }

    /// Look up one descriptor under the same lease as the log.
    pub fn enrolled(self, descriptor: [u8; 32]) -> io::Result<bool> {
        Ok(self.base.get(&descriptor_key(&descriptor))?.as_deref() == Some(&[1]))
    }

    /// Iterate (after, through]. Short reads must fail even on the second
    /// pass, e.g. if a storage error occurs while replaying missing commits.
    pub fn entries(self, after: u64, through: u64)
        -> io::Result<Box<dyn Iterator<Item = io::Result<Entry<'a>>> + 'a>>
    {
        let state = self.state;
        if after < state.snap_index || after > through || through > self.last() {
            return Err(invalid("journal range outside retained log"));
        }
        if self.streamed() {
            let mut rows = base::entries(self.base, after, false)?;
            return Ok(Box::new((after + 1..=through).map(move |_| {
                let (index, term, row) = rows.next().ok_or_else(|| invalid("short journal range"))??;
                validate_command(&row[8..]).map_err(invalid)?;
                Ok(Entry { index, term, bytes: std::borrow::Cow::Owned(row.into_vec()) })
            })));
        }
        Ok(Box::new((after + 1..=through).map(move |index| {
            let (term, raw) = &state.entries[(index - state.snap_index - 1) as usize];
            Ok(Entry { index, term: *term, bytes: std::borrow::Cow::Borrowed(raw) })
        })))
    }

    pub fn entry(self, index: u64) -> io::Result<Entry<'a>> {
        if index <= self.state.snap_index || index > self.last() {
            return Err(invalid("journal index outside retained log"));
        }
        if self.streamed() {
            let row = self.base.get(&base::entry_key(index))?.ok_or_else(|| invalid("missing journal entry"))?;
            let term = crate::bytes::Reader::new(&row).u64().map_err(invalid)?;
            validate_command(&row[8..]).map_err(invalid)?;
            return Ok(Entry { index, term, bytes: std::borrow::Cow::Owned(row) });
        }
        let (term, raw) = &self.state.entries[(index - self.state.snap_index - 1) as usize];
        Ok(Entry { index, term: *term, bytes: std::borrow::Cow::Borrowed(raw) })
    }
}

/// The checked extent moves with the native lease. A single small page
/// may be reused during startup, including by offline users. A live direct
/// writer releases even that page before opening admission.
struct Recovered {
    sequence: u64,
    state: SavedState<Vec<u8>>,
    streamed_last: Option<u64>,
}

impl Recovered {
    fn read(base: &dyn Base, identity: &Identity, stream: bool) -> io::Result<Self> {
        if base.get(base::KEY_HARD)?.is_none_or(|v| v.len() != 18) {
            return Err(invalid("log hard state is missing or malformed"));
        }
        let (sequence, mut state) = base::load_header(base, identity, u16::MAX)?;
        let mut last = state.snap_index;
        let mut page = 64 * 1024;
        let mut streamed_last = None;
        for row in base::entries(base, state.snap_index, true)? {
            let (index, term, value) = row?;
            last = index;
            if term > state.hard.term {
                return Err(invalid("log has invalid committed prefix or term"));
            }
            let raw = &value[8..];
            validate_command(raw).map_err(invalid)?;
            if stream && (streamed_last.is_some() || raw.len() > page || state.entries.len() == 64) {
                state.entries = Vec::new();
                streamed_last = Some(index);
            } else {
                page = page.saturating_sub(raw.len());
                state.entries.push((term, raw.to_vec()));
            }
        }
        if state.hard.commit < state.snap_index || state.hard.commit > last || state.snap_term > state.hard.term {
            return Err(invalid("log has invalid committed prefix or term"));
        }
        Ok(Self { sequence, state, streamed_last })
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
        if base.rows()?.next().transpose()?.is_some() {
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
        Self::open_checked(base, identity, authority, None, false)
    }
    fn database_binding(&self) -> std::io::Result<Option<Vec<u8>>> {
        self.base.get(KEY_DATABASE)
    }
    pub fn open(
        base: Box<dyn Base>,
        identity: &Identity,
        authority: &[u8],
    ) -> Result<Self, String> {
        Self::open_checked(base, identity, authority, None, false).map_err(|e| e.to_string())
    }

    fn open_checked(
        base: Box<dyn Base>,
        identity: &Identity,
        authority: &[u8],
        checked: Option<Recovered>,
        stream: bool,
    ) -> io::Result<Self> {
        if base.get(KEY_FORMAT)?.as_deref() != Some(FORMAT)
            || base.get(KEY_AUTHORITY)?.as_deref() != Some(authority)
        {
            return Err(invalid(
                "log format, authority or durability policy mismatch",
            ));
        }
        let Recovered { sequence, state, streamed_last } = match checked {
            Some(saved) => {
                if base.get(base::KEY_ID)? != Some(base::identity_bytes(identity))
                    || base.get(base::KEY_C)?.as_deref() != Some(&saved.sequence.to_le_bytes())
                {
                    return Err(invalid("journal identity or sequence changed during open"));
                }
                saved
            }
            None => Recovered::read(&*base, identity, stream)?,
        };
        Ok(Self {
            base,
            sequence,
            state,
            streamed_last,
            failed: false,
            checkpoint_order: None,
        })
    }
    #[cfg(feature = "rocksdb")]
    pub fn pending_wal(&self) -> Option<crate::rocks::WalBarrier> {
        self.base.pending_wal()
    }
    #[cfg(feature = "rocksdb")]
    pub fn local_wal(&mut self) -> Option<crate::rocks::WalBarrier> {
        self.streamed_last?;
        self.base.local_wal()
    }

    pub fn view(&self) -> View<'_> {
        View { state: &self.state, base: &*self.base, streamed_last: self.streamed_last }
    }

    /// Only direct, append-only ownership may release the dense suffix.
    pub fn stream(&mut self) {
        self.streamed_last = Some(self.view().last());
        self.state.entries = Vec::new();
    }

    /// Recover the dense representation before handing the lease to Raft.
    pub fn materialize(&mut self, suffix: Vec<(u64, Vec<u8>)>) -> io::Result<()> {
        if let Some(last) = self.streamed_last {
            let through = last.checked_sub(suffix.len() as u64)
                .ok_or_else(|| invalid("longer cache than journal"))?;
            let mut entries = Vec::new();
            for row in self.view().entries(self.state.snap_index, through)? {
                let row = row?;
                entries.push((row.term, row.command().to_vec()));
            }
            entries.extend(suffix);
            self.state.entries = entries;
            self.streamed_last = None;
        }
        Ok(())
    }

    pub fn persist(&mut self, mut record: Record<Vec<u8>>) -> Result<(), String> {
        self.save(&mut record, CheckpointMarkers::default(), false)
    }

    /// Replace the checkpoint marker in the selector's atomic batch.
    /// A crash cannot detach it from the selector or its covered commands.
    pub fn persist_checkpoint(&mut self, mut record: Record<Vec<u8>>, markers: CheckpointMarkers)
        -> Result<(), String>
    {
        if record.snapshot.is_none() {
            return Err("missing checkpoint selector".into());
        }
        self.save(&mut record, markers, false)
    }

    /// Return the very bytes that were persisted so the caller can pin them
    /// through application without duplicating the command.
    pub fn append(&mut self, hard: Hard, bytes: Vec<u8>) -> (Result<(), String>, Vec<u8>) {
        self.append_direct(hard, bytes, false)
    }

    /// Only the append-only direct driver may defer the WAL sync. Structural
    /// records including votes, snapshot selection and trim always use persist.
    pub fn append_direct(
        &mut self,
        hard: Hard,
        bytes: Vec<u8>,
        defer: bool,
    ) -> (Result<(), String>, Vec<u8>) {
        if self.streamed_last.is_none() || self.view().last().checked_add(1) != Some(hard.commit) {
            return (Err("invalid direct journal append".into()), bytes);
        }
        // A disk barrier is mandatory for a new term, a vote or the
        // commitment of any earlier pending entries, even on the direct path.
        let defer = defer
            && hard.term == self.state.hard.term
            && hard.vote == self.state.hard.vote
            && self.state.hard.commit == self.view().last();
        let mut record = Record {
            hard: Some(hard), replace_from: Some(hard.commit),
            entries: vec![(hard.term, bytes)], ..Record::default()
        };
        let result = self.save(&mut record, CheckpointMarkers::default(), defer);
        (result, record.entries.pop().expect("one direct entry").1)
    }

    fn save(&mut self, record: &mut Record<Vec<u8>>, markers: CheckpointMarkers, defer: bool)
        -> Result<(), String>
    {
        if self.failed {
            return Err("log requires recovery after an uncertain write".into());
        }
        let last = self.view().last();
        if self.streamed_last.is_some() && (record.snapshot.as_ref().is_some_and(|s| !s.keep)
            || record.replace_from.is_some_and(|from| Some(from) != last.checked_add(1))) {
            return Err("streamed journal requires an append or retaining checkpoint".into());
        }
        validate_record(&self.state, last, record)?;
        let sequence = self
            .sequence
            .checked_add(1)
            .ok_or("log sequence exhausted")?;
        let mut top = last;
        let mut ops = Vec::new();
        base::ops_for(record, sequence, &mut top, &mut ops);
        if let Some(previous) = markers.previous {
            let marker = descriptor_key(&previous);
            let mut marker_end = marker.clone();
            marker_end.push(0);
            ops.push(Op::DeleteRange(marker, marker_end));
        }
        if let Some(key) = markers.selected {
            ops.push(Op::Put(descriptor_key(&key), vec![1]));
        }
        let order = record.snapshot.as_ref().map(|cut| checkpoint_order(&ops, cut)).transpose()?;
        let result = if defer {
            self.base.append_unforced(&ops)
        } else {
            self.base.persist(&ops)
        };
        if let Err(error) = result {
            self.failed = true;
            return Err(error.to_string());
        }
        // Validation precedes persistence. No validation failure can expose a
        // partially updated in-memory authority after the batch is saved.
        if self.streamed_last.is_some() {
            if let Some(hard) = record.hard.take() {
                self.state.hard = hard;
            }
            if let Some(snap) = record.snapshot.take() {
                self.state.snap_index = snap.index;
                self.state.snap_term = snap.term;
                self.state.image = snap.image;
            }
            self.streamed_last = Some(top);
        } else {
            self.state.apply(std::mem::take(record))?;
        }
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
        let key = descriptor_key(&descriptor);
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
        if let Err(error) = self.copy_rows(&mut *destination.base) {
            destination.failed = true;
            return Err(error.to_string());
        }
        destination.sequence = self.sequence;
        destination.state = self.state.clone();
        destination.streamed_last = self.streamed_last;
        Ok(())
    }

    // A private converter must not assemble a multi-gigabyte write batch.
    // Remove the format key in the first batch and restore it only after
    // persisting every earlier batch. A partial copy cannot pass open.
    fn copy_rows(&self, destination: &mut dyn Base) -> io::Result<()> {
        let mut ops = Vec::new();
        for row in destination.rows()? {
            let key = row?.0.into_vec();
            let mut end = key.clone();
            end.push(0);
            ops.push(Op::DeleteRange(key, end));
        }
        let mut format = None;
        let mut bytes = 0;
        let mut staged = false;
        for row in self.base.rows()? {
            let (key, value) = row?;
            if key.as_ref() == KEY_FORMAT {
                format = Some(value.into_vec());
                continue;
            }
            bytes += key.len() + value.len();
            ops.push(Op::Put(key.into_vec(), value.into_vec()));
            if self.streamed_last.is_some() && (bytes >= 4 << 20 || ops.len() >= 1024) {
                destination.persist(&ops)?;
                staged = true;
                ops.clear();
                bytes = 0;
            }
        }
        if staged {
            destination.flush()?;
        }
        ops.push(Op::Put(KEY_FORMAT.to_vec(), format.ok_or_else(|| invalid("missing log format"))?));
        destination.persist(&ops)?;
        destination.flush()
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
fn validate_record(state: &SavedState<Vec<u8>>, last: u64, record: &Record<Vec<u8>>) -> Result<(), String> {
    let hard = record.hard.unwrap_or(state.hard);
    let (snap, last) = if let Some(s) = &record.snapshot {
        if s.index < state.snap_index
            || s.index == u64::MAX
            || s.term > hard.term
            || s.image.is_none()
            || (s.keep && s.index > last)
            || (!s.keep && s.index < state.hard.commit)
        {
            return Err("invalid log snapshot".into());
        }
        (s.index, if s.keep { last } else { s.index })
    } else {
        (state.snap_index, last)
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
enum Access { Live, Direct, Offline { stream: bool } }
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
        Self::open_inner(path, create, sync, placement, binding, Access::Live, resolve)
    }

    pub fn open_direct(
        path: &std::path::Path,
        create: bool,
        sync: bool,
        placement: &JournalPlacement,
        binding: Option<Binding>,
        resolve: impl FnMut(Option<&[u8]>) -> Result<(Identity, Vec<u8>), String>,
    ) -> io::Result<Self> {
        Self::open_inner(path, create, sync, placement, binding, Access::Direct, resolve)
    }

    /// Offline conversion may read either kind of authority, without
    /// creating anything or authorizing a live driver.
    pub fn open_offline(
        path: &std::path::Path,
        sync: bool,
        placement: &JournalPlacement,
        stream: bool,
        resolve: impl FnMut(Option<&[u8]>) -> Result<(Identity, Vec<u8>), String>,
    ) -> io::Result<Self> {
        Self::open_inner(
            path,
            false,
            sync,
            &placement.existing_only(),
            None,
            Access::Offline { stream },
            resolve,
        )
    }

    fn open_inner(
        path: &std::path::Path,
        create: bool,
        sync: bool,
        placement: &JournalPlacement,
        binding: Option<Binding>,
        access: Access,
        mut resolve: impl FnMut(Option<&[u8]>) -> Result<(Identity, Vec<u8>), String>,
    ) -> io::Result<Self> {
        use crate::base::Base;
        use crate::crash::crash_point;
        let offline = matches!(access, Access::Offline { .. });
        let stream = matches!(access, Access::Direct | Access::Offline { stream: true });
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
            let journal = Journal::open_checked(Box::new(base), &identity, &authority, checked, stream)?;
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
                streamed_last: journal.streamed_last,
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
