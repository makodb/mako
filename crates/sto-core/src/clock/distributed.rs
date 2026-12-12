//! HLC transaction authority and separately represented epochs.
//!
//! A coordinator binds the selected HLC to its permanent logical-shard origin.
//! Participants advance beyond read dependencies; recovery observes committed
//! timestamps before admission. A timestamp does not certify global completion.
pub use super::MakoTimestamp;
use std::{
    fmt,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DistributedClockError {
    InvalidTimestamp,
    Exhausted,
}
impl fmt::Display for DistributedClockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidTimestamp => "invalid HLC timestamp",
            Self::Exhausted => "HLC timestamp exhausted",
        })
    }
}
impl std::error::Error for DistributedClockError {}

/// Protocol epoch. It never participates in timestamp ordering or packing.
#[repr(transparent)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "protocol", derive(serde::Serialize, serde::Deserialize))]
pub struct DistributedTerm(u32);
impl DistributedTerm {
    pub const fn new(term: u32) -> Result<Self, DistributedClockError> {
        Ok(Self(term))
    }
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// Version timestamp plus independent epoch. Disk encoding is exactly 20 bytes;
/// native ABI padding is never serialized.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "protocol", derive(serde::Serialize, serde::Deserialize))]
pub struct CommitTime {
    timestamp: MakoTimestamp,
    term: DistributedTerm,
}
impl CommitTime {
    pub const ZERO: Self = Self {
        timestamp: MakoTimestamp::ZERO,
        term: DistributedTerm(0),
    };
    pub const ENCODED_LEN: usize = 20;
    pub const fn new(timestamp: MakoTimestamp, term: DistributedTerm) -> Self {
        Self { timestamp, term }
    }
    pub const fn timestamp(self) -> MakoTimestamp {
        self.timestamp
    }
    pub const fn term(self) -> DistributedTerm {
        self.term
    }
    pub const fn is_zero(self) -> bool {
        self.timestamp.is_zero() && self.term.0 == 0
    }
    pub const fn is_valid(self) -> bool {
        self.timestamp.is_valid()
    }
    pub fn to_be_bytes(self) -> [u8; 20] {
        let mut bytes = [0; 20];
        bytes[..16].copy_from_slice(&self.timestamp.to_be_bytes());
        bytes[16..].copy_from_slice(&self.term.0.to_be_bytes());
        bytes
    }
    pub fn from_be_bytes(bytes: [u8; 20]) -> Option<Self> {
        let timestamp = MakoTimestamp::from_be_bytes(bytes[..16].try_into().ok()?)?;
        let term = DistributedTerm(u32::from_be_bytes(bytes[16..].try_into().ok()?));
        if timestamp.is_zero() && term.0 != 0 {
            return None;
        }
        Some(Self::new(timestamp, term))
    }
}

/// One process-wide allocator. Its complete HLC floor is protected together;
/// no physical, logical or origin bits are truncated into a narrow counter.
#[derive(Debug)]
pub struct DistributedClock {
    last: Mutex<MakoTimestamp>,
}
impl Default for DistributedClock {
    fn default() -> Self {
        Self::new()
    }
}
impl DistributedClock {
    pub const fn new() -> Self {
        Self {
            last: Mutex::new(MakoTimestamp::ZERO),
        }
    }
    pub fn reserve(&self) -> Result<MakoTimestamp, DistributedClockError> {
        self.reserve_after(MakoTimestamp::ZERO)
    }
    pub fn reserve_after(
        &self,
        lower: MakoTimestamp,
    ) -> Result<MakoTimestamp, DistributedClockError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| DistributedClockError::InvalidTimestamp)?
            .as_micros();
        let now = u64::try_from(now).map_err(|_| DistributedClockError::Exhausted)?;
        self.reserve_at(now, lower)
    }
    fn reserve_at(
        &self,
        now: u64,
        lower: MakoTimestamp,
    ) -> Result<MakoTimestamp, DistributedClockError> {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        *last = (*last).max(lower);
        let mut physical = now.max(last.physical_us());
        let logical = if physical > last.physical_us() {
            0
        } else if let Some(next) = last.logical().checked_add(1) {
            next
        } else {
            physical = physical
                .checked_add(1)
                .ok_or(DistributedClockError::Exhausted)?;
            0
        };
        let next = MakoTimestamp::new(physical, logical, 1).expect("nonzero proposal origin");
        debug_assert!(next > *last);
        *last = next;
        Ok(next)
    }
    pub fn observe(&self, timestamp: MakoTimestamp) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        *last = (*last).max(timestamp);
    }
    pub fn is_exhausted(&self) -> bool {
        let last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        last.physical_us() == u64::MAX && last.logical() == u32::MAX
    }
}
static GLOBAL_DISTRIBUTED: DistributedClock = DistributedClock::new();
pub fn global_distributed() -> &'static DistributedClock {
    &GLOBAL_DISTRIBUTED
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DistributedDependencies {
    max_read: Option<MakoTimestamp>,
}
impl DistributedDependencies {
    pub const fn new() -> Self {
        Self { max_read: None }
    }
    pub fn observe_read(&mut self, decision: CommitTime) {
        self.max_read = Some(
            self.max_read
                .map_or(decision.timestamp, |old| old.max(decision.timestamp)),
        );
    }
    pub const fn max_read_timestamp(&self) -> Option<MakoTimestamp> {
        self.max_read
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ts(p: u64, l: u32, o: u32) -> MakoTimestamp {
        MakoTimestamp::new(p, l, o).unwrap()
    }
    #[test]
    fn canonical_time_keeps_all_bits_and_epoch_separate() {
        let timestamp = ts((1u64 << 60) + 19, u32::MAX - 3, u32::MAX - 1);
        let time = CommitTime::new(timestamp, DistributedTerm::new(u32::MAX).unwrap());
        assert_eq!(CommitTime::from_be_bytes(time.to_be_bytes()), Some(time));
        assert_eq!(&time.to_be_bytes()[..16], &timestamp.to_be_bytes());
        assert_eq!(time.to_be_bytes().len(), 20);
        assert_eq!(CommitTime::from_be_bytes([0; 20]), Some(CommitTime::ZERO));
        let mut malformed = time.to_be_bytes();
        malformed[12..16].fill(0);
        assert!(CommitTime::from_be_bytes(malformed).is_none());
        assert_eq!(std::mem::size_of::<MakoTimestamp>(), 16);
    }
    #[test]
    fn physical_rollback_remote_observation_and_logical_carry_preserve_order() {
        let c = DistributedClock::new();
        let a = c.reserve_at(100, MakoTimestamp::ZERO).unwrap();
        let b = c.reserve_at(90, MakoTimestamp::ZERO).unwrap();
        assert!(b > a);
        let remote = ts(200, u32::MAX, 9);
        c.observe(remote);
        let d = c.reserve_at(90, MakoTimestamp::ZERO).unwrap();
        assert_eq!(d, ts(201, 0, 1));
        c.observe(a);
        assert!(c.reserve_at(10, MakoTimestamp::ZERO).unwrap() > d);
    }
    #[test]
    fn recovery_floor_and_terminal_exhaustion_never_reset() {
        let c = DistributedClock::new();
        c.observe(ts(1u64 << 55, 17, 23));
        assert!(c.reserve_at(1, MakoTimestamp::ZERO).unwrap() > ts(1u64 << 55, 17, 23));
        c.observe(MakoTimestamp::MAX);
        assert!(c.is_exhausted());
        c.observe(ts(1, 0, 1));
        // Exhaustion holds at every physical reading, so inject both extremes.
        // The public entry points read the wall clock, which Miri rejects.
        let exhausted = Err(DistributedClockError::Exhausted);
        assert_eq!(c.reserve_at(0, MakoTimestamp::ZERO), exhausted);
        assert_eq!(c.reserve_at(u64::MAX, ts(1, 0, 1)), exhausted);
        // The public entry points add only the wall-clock read. Keep them
        // covered in native runs; Miri runs isolated and cannot read it.
        #[cfg(not(miri))]
        {
            assert_eq!(c.reserve(), exhausted);
            assert_eq!(c.reserve_after(ts(1, 0, 1)), exhausted);
        }
    }
    #[test]
    fn concurrent_reservations_are_unique_and_above_dependencies() {
        let c = DistributedClock::new();
        let floor = ts(1000, 7, 9);
        let mut values = std::thread::scope(|s| {
            let jobs = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        (0..128)
                            .map(|_| c.reserve_at(10, floor).unwrap())
                            .collect::<Vec<_>>()
                    })
                })
                .collect::<Vec<_>>();
            jobs.into_iter()
                .flat_map(|j| j.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert!(values.iter().all(|v| *v > floor));
        values.sort();
        values.dedup();
        assert_eq!(values.len(), 1024);
    }
    #[test]
    fn dependency_order_uses_hlc_without_epoch() {
        let mut d = DistributedDependencies::new();
        d.observe_read(CommitTime::new(
            ts(20, 0, 1),
            DistributedTerm::new(0).unwrap(),
        ));
        d.observe_read(CommitTime::new(
            ts(19, 0, 1),
            DistributedTerm::new(u32::MAX).unwrap(),
        ));
        assert_eq!(d.max_read_timestamp(), Some(ts(20, 0, 1)));
    }
}
