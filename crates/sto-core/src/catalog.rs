//! Bounded publication facts for live table/prefix views.
//!
//! Adapters register every physical writer before it can install, including
//! writers that started before a scope existed. Register a pin before capturing
//! its physical base, then certify its facts after all distributed captures.
//! A pin is neither a physical snapshot nor permission to write. It does not
//! replace row/range OCC dependencies, native locks, routing or outcome authority.
//! Installation must finish before `published`, and physical cleanup must finish
//! before `complete`. Unknown installation/cleanup permanently fences the domain.
use std::collections::BTreeMap;
use std::ops::Bound;
use std::sync::{Arc, Mutex, MutexGuard};

mod atomic;
pub use atomic::{BatchError, MAX_BATCH_ROWS};
pub mod adoption;

/// Whether both scan bounds stay inside one byte prefix. The exact prefix
/// successor is permitted only as an excluded upper bound. An empty prefix
/// spans all keys; a nonempty all-0xff prefix has no finite upper bound.
/// This checks authority even for empty/inverted ranges and zero-row requests.
/// Adapters must separately enforce their key, row and byte limits.
pub fn contains_range(prefix: &[u8], lower: Bound<&[u8]>, upper: Bound<&[u8]>) -> bool {
    let lower_ok = match lower {
        Bound::Unbounded => prefix.is_empty(),
        Bound::Included(key) | Bound::Excluded(key) => key.starts_with(prefix),
    };
    let last = prefix.iter().rposition(|byte| *byte != u8::MAX);
    let upper_ok = match upper {
        Bound::Unbounded => last.is_none(),
        Bound::Included(key) => key.starts_with(prefix),
        Bound::Excluded(key) => {
            key.starts_with(prefix)
                || last.is_some_and(|i| {
                    key.len() == i + 1 && key[..i] == prefix[..i] && key[i] == prefix[i] + 1
                })
        }
    };
    lower_ok && upper_ok
}

pub const MAX_SCOPES: usize = 128;
pub const MAX_PINS: usize = 128;
pub const MAX_SCOPE_BYTES: usize = 1024 * 1024;
pub const MAX_WRITERS: usize = MAX_BATCH_ROWS;
pub const MAX_WRITER_BYTES: usize = crate::limits::MAX_TRANSACTION_BYTES;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Invalid,
    Capacity,
    Fenced,
}
pub type Result<T> = std::result::Result<T, Error>;

/// Payload bytes include the table ID and prefix/key. Entry counts separately
/// bound fixed metadata. Limits cannot exceed the component's hard budgets.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub scopes: usize,
    pub pins: usize,
    pub scope_bytes: usize,
    pub writers: usize,
    pub writer_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            scopes: MAX_SCOPES,
            pins: MAX_PINS,
            scope_bytes: MAX_SCOPE_BYTES,
            writers: MAX_WRITERS,
            writer_bytes: MAX_WRITER_BYTES,
        }
    }
}
impl Limits {
    fn valid(self) -> bool {
        self.scopes > 0
            && self.scopes <= MAX_SCOPES
            && self.pins > 0
            && self.pins <= MAX_PINS
            && self.scope_bytes > 0
            && self.scope_bytes <= MAX_SCOPE_BYTES
            && self.writers > 0
            && self.writers <= MAX_WRITERS
            && self.writer_bytes > 0
            && self.writer_bytes <= MAX_WRITER_BYTES
    }
}
#[derive(Clone)]
pub struct Registry(Arc<Domain>);
struct Domain {
    limits: Limits,
    state: Mutex<State>,
}
#[derive(Default)]
struct State {
    fenced: bool,
    serial: u64,
    scope_bytes: usize,
    pins: usize,
    writer_bytes: usize,
    scopes: BTreeMap<u64, ScopeState>,
    writers: BTreeMap<u64, WriterState>,
}
struct Scope {
    id: u64,
    table: u64,
    prefix: Vec<u8>,
}
impl Scope {
    fn contains(&self, table: u64, key: &[u8]) -> bool {
        self.table == table && key.starts_with(&self.prefix)
    }
    fn bytes(&self) -> usize {
        8 + self.prefix.len()
    }
}
struct ScopeState {
    scope: Arc<Scope>,
    pins: usize,
    generation: u64,
    writers: u64,
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Preparing,
    External,
    Installing,
    Published,
}
struct WriterState {
    table: u64,
    key: Vec<u8>,
    owner: Option<crate::OwnerId>,
    phase: Phase,
}
impl WriterState {
    fn bytes(&self) -> usize {
        8 + self.key.len()
    }
}

/// Clones share one logical reservation and never recapture publication facts.
#[derive(Clone)]
pub struct Pin(Arc<Lease>);
struct Lease {
    domain: Arc<Domain>,
    scope: Arc<Scope>,
    captured: u64,
}

/// The native lock owner retains this fact through physical cleanup. A failed
/// lock acquisition can drop it before installation. Abandoning a physical lock
/// requires explicit `Registry::fence`, even if installation has not started.
#[must_use = "retain publication ownership through confirmed physical cleanup"]
pub struct Writer {
    domain: Arc<Domain>,
    id: u64,
    finished: bool,
}

/// A physical row lock whose publications go through `Registry::publish_atomic`.
/// Retain it until confirmed lock release, including abort and replay cleanup.
/// Dropping it without completion permanently fences the publication domain.
#[must_use = "retain until the native row lock has been released"]
pub struct ExternalWriter(Writer);
impl ExternalWriter {
    /// The physical lock is released. Any committed effects have already passed
    /// through `publish_atomic`; do not also count them with `Writer::published`.
    pub fn complete(mut self) -> Result<()> {
        self.0.finish(Some(Phase::External))
    }
    pub fn resolve(self) -> Result<()> {
        self.0.resolve()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Facts {
    pub captured: u64,
    pub current: u64,
    pub writers: u64,
}
/// One atomic sample of scoped publication and native writer ownership.
/// The owner identity must come from the validating transaction context in the
/// same native lock domain. It grants no permission to acquire or release locks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OwnerFacts {
    pub publication: Facts,
    pub owned_writers: u64,
}
impl Facts {
    pub fn is_current(self) -> bool {
        self.captured == self.current && self.writers == 0
    }
}
impl Domain {
    fn lock(&self) -> Result<MutexGuard<'_, State>> {
        let state = self.state.lock().map_err(|_| Error::Fenced)?;
        if state.fenced {
            return Err(Error::Fenced);
        }
        Ok(state)
    }
    // Cleanup remains possible after fencing or mutex poisoning. Neither can
    // reopen this domain; recovering storage creates a new registry identity.
    fn cleanup(&self) -> MutexGuard<'_, State> {
        match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => {
                let mut state = poisoned.into_inner();
                state.fenced = true;
                state
            }
        }
    }
}
impl Registry {
    pub fn new(limits: Limits) -> Result<Self> {
        if !limits.valid() {
            return Err(Error::Invalid);
        }
        Ok(Self(Arc::new(Domain {
            limits,
            state: Mutex::new(State::default()),
        })))
    }
    pub fn check(&self) -> Result<()> {
        drop(self.0.lock()?);
        Ok(())
    }
    pub fn fence(&self) {
        self.0.cleanup().fenced = true;
    }

    /// This must precede physical capture. Publication checks alone do not
    /// prove that a separately obtained snapshot corresponds to this marker.
    pub fn capture(&self, table: u64, prefix: &[u8]) -> Result<Pin> {
        if prefix.len() > crate::limits::MAX_KEY {
            return Err(Error::Capacity);
        }
        let mut state = self.0.lock()?;
        if state.pins == self.0.limits.pins {
            return Err(Error::Capacity);
        }
        if let Some(id) = state
            .scopes
            .values()
            .find(|entry| entry.scope.table == table && entry.scope.prefix == prefix)
            .map(|entry| entry.scope.id)
        {
            state.pins += 1;
            let entry = state.scopes.get_mut(&id).expect("existing scope");
            entry.pins += 1;
            return Ok(Pin(Arc::new(Lease {
                domain: self.0.clone(),
                scope: entry.scope.clone(),
                captured: entry.generation,
            })));
        }
        let bytes = 8 + prefix.len();
        if state.scopes.len() == self.0.limits.scopes
            || state.scope_bytes.saturating_add(bytes) > self.0.limits.scope_bytes
        {
            return Err(Error::Capacity);
        }
        let id = state.serial.checked_add(1).ok_or(Error::Capacity)?;
        let scope = Arc::new(Scope {
            id,
            table,
            prefix: prefix.to_vec(),
        });
        // Include locks that predate this registration, even if they already
        // installed their own row but have not confirmed physical completion.
        let writers = state
            .writers
            .values()
            .filter(|writer| scope.contains(writer.table, &writer.key))
            .count() as u64;
        state.serial = id;
        state.scope_bytes += bytes;
        state.pins += 1;
        state.scopes.insert(
            id,
            ScopeState {
                scope: scope.clone(),
                pins: 1,
                generation: 0,
                writers,
            },
        );
        Ok(Pin(Arc::new(Lease {
            domain: self.0.clone(),
            scope,
            captured: 0,
        })))
    }

    /// One reservation per row installation. Coalesced batches may register
    /// several keys; each key is published exactly once. Values stay in STO.
    pub fn writer(&self, table: u64, key: &[u8]) -> Result<Writer> {
        self.writer_inner(table, key, None)
    }

    /// Register the owner of the physical lock before attempting acquisition.
    /// One registry must use one owner-ID domain. Retain the reservation until
    /// physical cleanup, just as for an untagged writer. A failed acquisition
    /// may drop its preflight reservation. Untagged writers stay foreign to all
    /// owners, and publication generations always include every writer.
    pub fn writer_for_owner(
        &self,
        table: u64,
        key: &[u8],
        owner: crate::OwnerId,
    ) -> Result<Writer> {
        self.writer_inner(table, key, Some(owner))
    }

    fn writer_inner(
        &self,
        table: u64,
        key: &[u8],
        owner: Option<crate::OwnerId>,
    ) -> Result<Writer> {
        if key.len() > crate::limits::MAX_KEY {
            return Err(Error::Capacity);
        }
        let mut state = self.0.lock()?;
        let bytes = 8 + key.len();
        if state.writers.len() == self.0.limits.writers
            || state.writer_bytes.saturating_add(bytes) > self.0.limits.writer_bytes
        {
            return Err(Error::Capacity);
        }
        let id = state.serial.checked_add(1).ok_or(Error::Capacity)?;
        // Reserve generation space before any irreversible physical change.
        // Published-but-not-completed writers conservatively retain credit.
        for entry in state.scopes.values() {
            if entry.scope.contains(table, key)
                && entry
                    .generation
                    .checked_add(entry.writers)
                    .and_then(|n| n.checked_add(1))
                    .is_none()
            {
                return Err(Error::Capacity);
            }
        }
        state.serial = id;
        state.writer_bytes += bytes;
        state.writers.insert(
            id,
            WriterState {
                table,
                key: key.to_vec(),
                owner,
                phase: Phase::Preparing,
            },
        );
        for entry in state.scopes.values_mut() {
            if entry.scope.contains(table, key) {
                entry.writers += 1;
            }
        }
        Ok(Writer {
            domain: self.0.clone(),
            id,
            finished: false,
        })
    }
}
impl Default for Registry {
    fn default() -> Self {
        Self::new(Limits::default()).expect("valid catalog budgets")
    }
}
impl Pin {
    pub fn table(&self) -> u64 {
        self.0.scope.table
    }
    pub fn prefix(&self) -> &[u8] {
        &self.0.scope.prefix
    }
    pub fn belongs_to(&self, registry: &Registry) -> bool {
        Arc::ptr_eq(&self.0.domain, &registry.0)
    }
    pub fn same_scope(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0.scope, &other.0.scope)
    }
    pub fn facts(&self) -> Result<Facts> {
        let state = self.0.domain.lock()?;
        let entry = state.scopes.get(&self.0.scope.id).ok_or(Error::Fenced)?;
        Ok(Facts {
            captured: self.0.captured,
            current: entry.generation,
            writers: entry.writers,
        })
    }
    /// Preserve all publication and writer facts while reporting how many
    /// reservations belong to the supplied native owner. This includes writers
    /// that predate capture and writers awaiting cleanup after installation.
    /// Use ordinary `facts` for read-view certification and writer adoption.
    pub fn facts_for_owner(&self, owner: crate::OwnerId) -> Result<OwnerFacts> {
        let state = self.0.domain.lock()?;
        let entry = state.scopes.get(&self.0.scope.id).ok_or(Error::Fenced)?;
        let owned_writers = state
            .writers
            .values()
            .filter(|writer| {
                writer.owner == Some(owner) && self.0.scope.contains(writer.table, &writer.key)
            })
            .count() as u64;
        Ok(OwnerFacts {
            publication: Facts {
                captured: self.0.captured,
                current: entry.generation,
                writers: entry.writers,
            },
            owned_writers,
        })
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let mut state = self.domain.cleanup();
        state.pins -= 1;
        if let Some(entry) = state.scopes.get_mut(&self.scope.id) {
            entry.pins -= 1;
            if entry.pins == 0 {
                state.scopes.remove(&self.scope.id);
                state.scope_bytes -= self.scope.bytes();
            }
        } else {
            state.fenced = true;
        }
    }
}
impl Writer {
    /// Convert a preflight reservation after acquiring its native row lock.
    /// The adapter must route every physical installation through
    /// `Registry::publish_atomic`. An unsuccessful lock acquisition can instead
    /// drop the original preflight writer without fencing.
    pub fn retain_for_atomic_batch(self) -> Result<ExternalWriter> {
        {
            let mut state = self.domain.lock()?;
            let writer = state.writers.get_mut(&self.id).ok_or(Error::Invalid)?;
            if writer.phase != Phase::Preparing {
                return Err(Error::Invalid);
            }
            writer.phase = Phase::External;
        }
        Ok(ExternalWriter(self))
    }
    pub fn start_install(&mut self) -> Result<()> {
        let mut state = self.domain.lock()?;
        let writer = state.writers.get_mut(&self.id).ok_or(Error::Invalid)?;
        match writer.phase {
            Phase::Preparing => {
                writer.phase = Phase::Installing;
                Ok(())
            }
            Phase::Installing => Ok(()),
            Phase::External | Phase::Published => Err(Error::Invalid),
        }
    }
    /// Call after successful physical publication, while its locks remain held.
    /// Admission reserved all required counter space; this allocates no memory.
    pub fn published(&mut self) -> Result<()> {
        let mut state = self.domain.lock()?;
        let State {
            writers, scopes, ..
        } = &mut *state;
        let writer = writers.get_mut(&self.id).ok_or(Error::Invalid)?;
        if writer.phase != Phase::Installing {
            return Err(Error::Invalid);
        }
        for entry in scopes.values_mut() {
            if entry.scope.contains(writer.table, &writer.key) {
                entry.generation += 1;
            }
        }
        writer.phase = Phase::Published;
        Ok(())
    }
    /// No physical effect has started and any acquired native lock is released.
    pub fn cancel(mut self) -> Result<()> {
        self.finish(Some(Phase::Preparing))
    }
    /// The published row and its physical lock have completed successfully.
    pub fn complete(mut self) -> Result<()> {
        self.finish(Some(Phase::Published))
    }
    /// Explicitly confirmed cleanup after authority was lost. This can release
    /// metadata in a fenced domain but never makes old pins usable again.
    pub fn resolve(mut self) -> Result<()> {
        if !self.domain.cleanup().fenced {
            return Err(Error::Invalid);
        }
        self.finish(None)
    }
    fn finish(&mut self, expected: Option<Phase>) -> Result<()> {
        let mut state = self.domain.cleanup();
        let writer = state.writers.get(&self.id).ok_or(Error::Invalid)?;
        if expected.is_some_and(|phase| writer.phase != phase) {
            return Err(Error::Invalid);
        }
        remove_writer(&mut state, self.id);
        self.finished = true;
        Ok(())
    }
}
fn remove_writer(state: &mut State, id: u64) {
    let writer = state.writers.remove(&id).expect("live writer reservation");
    state.writer_bytes -= writer.bytes();
    for entry in state.scopes.values_mut() {
        if entry.scope.contains(writer.table, &writer.key) {
            entry.writers -= 1;
        }
    }
}
impl Drop for Writer {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let mut state = self.domain.cleanup();
        match state.writers.get(&self.id).map(|writer| writer.phase) {
            Some(Phase::Preparing) => remove_writer(&mut state, self.id),
            // Retain uncertain publication metadata and permanently refuse pins.
            _ => state.fenced = true,
        }
    }
}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
