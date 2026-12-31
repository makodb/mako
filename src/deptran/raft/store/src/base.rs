//! Atomic log state and its ordered key/value encoding.
//!
//! The applier folds durable records into it in one atomic batch each, c
//! included, so the base is always the replay of records 1..=c. A checkpoint
//! makes it durable (a waiting flush) and then deletes the WAL segments it
//! covers in the older segmented-WAL adapter. The shared journal instead uses
//! `Base::persist` and RocksDB WAL-backed batches directly. [`MemBase`] models
//! crash loss of writes that have not reached the persistence barrier.
//!
//! Keys: `h` hard state, `s` snapshot, `c` the last record folded in, `i` the
//! store's identity, `e<index, big-endian>` an entry (its term, then the
//! payload's codec bytes).

use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex};

use crate::bytes::{put_u16, put_u32, put_u64, Reader};
use crate::record::{Hard, Record, SnapRef};
use crate::segment::Identity;
use crate::state::SavedState;

/// One operation of an atomic batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Put(Vec<u8>, Vec<u8>),
    /// Deletes keys in [from, to).
    DeleteRange(Vec<u8>, Vec<u8>),
}

/// Ordered native rows. A storage error is an item, never end of range.
pub type Rows<'a> = Box<dyn Iterator<Item = io::Result<(Box<[u8]>, Box<[u8]>)>> + 'a>;

/// A key-value store with atomic batches and a waiting flush.
pub trait Base: Send {
    /// Applies the batch atomically (all or nothing at a crash).
    fn write(&mut self, ops: &[Op]) -> io::Result<()>;
    /// Atomically save a batch before acknowledging its durability.
    fn persist(&mut self, ops: &[Op]) -> io::Result<()> {
        self.write(ops)?;
        self.flush()
    }
    /// An ordinary direct append may return after writing the OS WAL.
    /// Other bases retain their stronger barrier.
    fn append_unforced(&mut self, ops: &[Op]) -> io::Result<()> {
        self.persist(ops)
    }
    /// Makes every write so far durable.
    fn flush(&mut self) -> io::Result<()>;
    /// Persist a journal cut before retiring any previous image. A base
    /// with a durable WAL may finish building the SST in the background.
    fn checkpoint_barrier(&mut self) -> io::Result<()> {
        self.flush()
    }
    /// A weak journal may have to sync its WAL before cache eviction.
    #[cfg(feature = "rocksdb")]
    fn pending_wal(&self) -> Option<crate::rocks::WalBarrier> {
        None
    }
    /// Acquire a barrier for a local writer using per-transaction sync.
    #[cfg(feature = "rocksdb")]
    fn local_wal(&mut self) -> Option<crate::rocks::WalBarrier> {
        None
    }
    fn get(&self, key: &[u8]) -> io::Result<Option<Vec<u8>>>;
    /// Seek to the first log key >= start. RocksDB streams the range under
    /// the journal lease. The in-memory test adapters can use scan.
    fn entries(&self, start: &[u8]) -> io::Result<Rows<'_>> {
        let start = start.to_vec();
        Ok(Box::new(self.scan(b"e")?.into_iter().filter(move |(k, _)| *k >= start)
            .map(|(key, value)| Ok((key.into(), value.into())))))
    }
    /// Stream every namespace for an offline copy under exclusive leases.
    fn rows(&self) -> io::Result<Rows<'_>> {
        Ok(Box::new(self.scan(b"")?.into_iter()
            .map(|(key, value)| Ok((key.into(), value.into())))))
    }
    /// Every key starting with `prefix`, in key order.
    fn scan(&self, prefix: &[u8]) -> io::Result<Vec<(Vec<u8>, Vec<u8>)>>;
}

pub const KEY_HARD: &[u8] = b"h";
pub const KEY_SNAP: &[u8] = b"s";
pub const KEY_C: &[u8] = b"c";
pub const KEY_ID: &[u8] = b"i";

pub fn entry_key(index: u64) -> Vec<u8> {
    let mut k = Vec::with_capacity(9);
    k.push(b'e');
    k.extend_from_slice(&index.to_be_bytes());
    k
}

pub fn identity_bytes(id: &Identity) -> Vec<u8> {
    let mut b = Vec::new();
    put_u32(&mut b, id.site);
    put_u32(&mut b, id.partition);
    put_u64(&mut b, id.fingerprint);
    put_u32(&mut b, id.format);
    b
}

pub(crate) fn snapshot_bytes(s: &SnapRef) -> Vec<u8> {
    let mut bytes = Vec::new();
    put_u64(&mut bytes, s.index);
    put_u64(&mut bytes, s.term);
    bytes.push(u8::from(s.keep));
    let name = s.image.as_deref().unwrap_or_default();
    // Refused, not truncated, as record.rs's encode refuses it.
    let n = u16::try_from(name.len()).expect("base: image name longer than 65535 bytes");
    put_u16(&mut bytes, n);
    bytes.extend_from_slice(name.as_bytes());
    bytes
}

/// The batch that folds `rec` (numbered `seq`) into the base: the same
/// outcome `SavedState::apply` gives, as puts and range deletes, then c.
/// Records state values at fixed keys, so folding one twice is harmless.
///
/// `top` bounds the highest entry index the base may hold (`u64::MAX`:
/// unknown) and is kept up to date. A record that replaces from past it only
/// appends and gets no range delete: an append writes one, so a saturated
/// run put hundreds of thousands of overlapping tombstones in each memtable,
/// whose flush RocksDB fragments in time superlinear in their number (2
/// minutes of a flush thread's CPU at a G2 shutdown; 1-2 s write stalls).
pub fn ops_for(rec: &Record<Vec<u8>>, seq: u64, top: &mut u64, ops: &mut Vec<Op>) {
    if let Some(h) = &rec.hard {
        let mut v = Vec::new();
        put_u64(&mut v, h.term);
        put_u16(&mut v, h.vote);
        put_u64(&mut v, h.commit);
        ops.push(Op::Put(KEY_HARD.to_vec(), v));
    }
    if let Some(s) = &rec.snapshot {
        ops.push(Op::Put(KEY_SNAP.to_vec(), snapshot_bytes(s)));
        ops.push(Op::DeleteRange(entry_key(0), entry_key(s.index + 1)));
        if !s.keep {
            ops.push(Op::DeleteRange(entry_key(s.index + 1), entry_key(u64::MAX)));
            *top = s.index;
        }
    }
    if let Some(from) = rec.replace_from {
        if from <= *top {
            ops.push(Op::DeleteRange(entry_key(from), entry_key(u64::MAX)));
        }
        *top = match rec.entries.len() as u64 {
            0 => (*top).min(from.saturating_sub(1)),
            n => from + n - 1,
        };
        for (k, (term, payload)) in rec.entries.iter().enumerate() {
            let mut v = Vec::with_capacity(8 + payload.len());
            put_u64(&mut v, *term);
            v.extend_from_slice(payload);
            ops.push(Op::Put(entry_key(from + k as u64), v));
        }
    }
    ops.push(Op::Put(KEY_C.to_vec(), seq.to_le_bytes().to_vec()));
}

pub(crate) fn decode_header(
    hard: Option<Vec<u8>>,
    snapshot: Option<Vec<u8>>,
    no_vote: u16,
) -> Result<SavedState<Vec<u8>>, String> {
    let mut state = SavedState::new(no_vote);
    if let Some(b) = hard {
        let mut r = Reader::new(&b);
        state.hard = Hard {
            term: r.u64()?,
            vote: r.u16()?,
            commit: r.u64()?,
        };
        if r.remaining() != 0 {
            return Err("base: trailing hard state bytes".into());
        }
    }
    if let Some(b) = snapshot {
        let mut r = Reader::new(&b);
        let index = r.u64()?;
        let term = r.u64()?;
        let keep = r.u8()?;
        if keep > 1 {
            return Err("base: invalid snapshot retention flag".into());
        }
        let n = r.u16()? as usize;
        let name =
            String::from_utf8(r.take(n)?.to_vec()).map_err(|e| format!("base: image name: {e}"))?;
        if r.remaining() != 0 {
            return Err("base: trailing snapshot bytes".into());
        }
        state.snap_index = index;
        state.snap_term = term;
        state.image = if name.is_empty() { None } else { Some(name) };
    }
    Ok(state)
}

/// Reads the base: (c, the saved state with payloads as codec bytes). Fails
/// closed on another server's base or a log with a gap.
pub fn load(
    base: &dyn Base,
    id: &Identity,
    no_vote: u16,
) -> Result<(u64, SavedState<Vec<u8>>), String> {
    load_checked(base, id, no_vote).map_err(|e| e.to_string())
}

pub(crate) fn load_checked(
    base: &dyn Base,
    id: &Identity,
    no_vote: u16,
) -> io::Result<(u64, SavedState<Vec<u8>>)> {
    let (c, mut state) = load_header(base, id, no_vote)?;
    for row in entries(base, state.snap_index, true)? {
        let (_, term, value) = row?;
        state.entries.push((term, value[8..].to_vec()));
    }
    Ok((c, state))
}

pub(crate) fn load_header(
    base: &dyn Base,
    id: &Identity,
    no_vote: u16,
) -> io::Result<(u64, SavedState<Vec<u8>>)> {
    let invalid = |message: String| io::Error::new(io::ErrorKind::InvalidData, message);
    match base.get(KEY_ID)? {
        Some(b) if b == identity_bytes(id) => {}
        Some(_) => {
            return Err(invalid(format!(
                "base: belongs to another server, not {id:?}"
            )))
        }
        None => return Err(invalid("base: no identity (not a store's base)".into())),
    }
    let c = match base.get(KEY_C)? {
        Some(b) if b.len() == 8 => u64::from_le_bytes(b.try_into().unwrap()),
        _ => return Err(invalid("base: no record number".into())),
    };
    let state =
        decode_header(base.get(KEY_HARD)?, base.get(KEY_SNAP)?, no_vote).map_err(invalid)?;
    Ok((c, state))
}

type LogRow = (u64, u64, Box<[u8]>);

/// The first scan includes *all* keys beginning with e, including malformed
/// keys and any stale entries below the snapshot. Later reads can seek.
pub(crate) fn entries(
    base: &dyn Base,
    after: u64,
    all: bool,
) -> io::Result<impl Iterator<Item = io::Result<LogRow>> + '_> {
    let invalid = |message: String| io::Error::new(io::ErrorKind::InvalidData, message);
    let mut expect = after.checked_add(1)
        .ok_or_else(|| invalid("base: snapshot index exhausted".into()))?;
    let start = if all { b"e".to_vec() } else { entry_key(expect) };
    Ok(base.entries(&start)?.map(move |row| {
        let (k, v) = row?;
        if k.len() != 9 || k[0] != b'e' {
            return Err(invalid("base: malformed entry key".into()));
        }
        let index = u64::from_be_bytes(k[1..9].try_into().unwrap());
        if index != expect {
            return Err(invalid(format!(
                "base: entry {index} where {expect} was expected"
            )));
        }
        let term = Reader::new(&v).u64().map_err(invalid)?;
        expect = expect.checked_add(1)
            .ok_or_else(|| invalid("base: entry index exhausted".into()))?;
        Ok((index, term, v))
    }))
}

// ------------------------------------------------------------------ MemBase

#[derive(Default)]
struct MemInner {
    current: BTreeMap<Vec<u8>, Vec<u8>>,
    durable: BTreeMap<Vec<u8>, Vec<u8>>,
    /// Batches allowed before the simulated failure (tests).
    budget: Option<u64>,
    failed: bool,
}

/// An in-memory base for the tests. Clones share one store; `crash` keeps
/// only what the last flush made durable.
#[derive(Clone, Default)]
pub struct MemBase {
    inner: Arc<Mutex<MemInner>>,
}

impl MemBase {
    pub fn new() -> Self {
        Self::default()
    }

    /// A power cut: unflushed batches are gone.
    pub fn crash(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.current = g.durable.clone();
        g.failed = false;
        g.budget = None;
    }

    /// Lets `n` more writes or flushes succeed; then every one fails.
    pub fn set_budget(&self, n: Option<u64>) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).budget = n;
    }

    fn spend(g: &mut MemInner) -> io::Result<()> {
        if g.failed {
            return Err(io::Error::other("MemBase: failed"));
        }
        if let Some(b) = g.budget.as_mut() {
            if *b == 0 {
                g.failed = true;
                return Err(io::Error::other("MemBase: failed"));
            }
            *b -= 1;
        }
        Ok(())
    }
}

impl Base for MemBase {
    fn append_unforced(&mut self, ops: &[Op]) -> io::Result<()> {
        // Model the OS cache. Reopening keeps current, power loss keeps durable.
        self.write(ops)
    }

    fn write(&mut self, ops: &[Op]) -> io::Result<()> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::spend(&mut g)?;
        for op in ops {
            match op {
                Op::Put(k, v) => {
                    g.current.insert(k.clone(), v.clone());
                }
                Op::DeleteRange(from, to) => {
                    let keys: Vec<Vec<u8>> = g.current.range(from.clone()..to.clone()).map(|(k, _)| k.clone()).collect();
                    for k in keys {
                        g.current.remove(&k);
                    }
                }
            }
        }
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::spend(&mut g)?;
        g.durable = g.current.clone();
        Ok(())
    }

    fn get(&self, key: &[u8]) -> io::Result<Option<Vec<u8>>> {
        Ok(self.inner.lock().unwrap_or_else(|e| e.into_inner()).current.get(key).cloned())
    }

    fn scan(&self, prefix: &[u8]) -> io::Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Ok(g.current.range(prefix.to_vec()..).take_while(|(k, _)| k.starts_with(prefix))
            .map(|(k, v)| (k.clone(), v.clone())).collect())
    }
}
