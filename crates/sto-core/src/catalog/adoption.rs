//! Local alias activation for a distributed admission round. This stores no
//! row state and grants no distributed authority. The owning transaction must
//! serialize transitions, bind the state to its exact alias, and reject final
//! validation while pending. Execution may keep reading the immutable base.
use super::{Error, Result};
use std::sync::atomic::{AtomicU64, Ordering};

const PENDING: u64 = 1;
const WRITABLE: u64 = 2;
const CANCELED: u64 = 3;
const MASK: u64 = 3;
pub const MAX_ATTEMPT: u64 = u64::MAX >> 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Admission {
    Pending,
    AlreadyWritable,
    SnapshotChanged,
    WriterBusy,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    Fresh,
    Pending,
    Writable,
}
#[derive(Default)]
pub struct State(AtomicU64);
impl State {
    pub fn is_writable(&self) -> bool {
        self.0.load(Ordering::Acquire) & MASK == WRITABLE
    }
    pub fn is_pending(&self) -> bool {
        self.0.load(Ordering::Acquire) & MASK == PENDING
    }
    pub fn reserves_scope(&self) -> bool {
        matches!(self.0.load(Ordering::Acquire) & MASK, PENDING | WRITABLE)
    }
    fn valid(attempt: u64) -> Result<()> {
        if attempt == 0 {
            Err(Error::Invalid)
        } else if attempt > MAX_ATTEMPT {
            Err(Error::Capacity)
        } else {
            Ok(())
        }
    }
    /// Inspect before native admission checks. Repeated pending requests are
    /// idempotent. A canceled or refused attempt cannot begin again.
    pub fn stage(&self, attempt: u64) -> Result<Stage> {
        Self::stage_raw(self.0.load(Ordering::Acquire), attempt)
    }
    fn stage_raw(raw: u64, attempt: u64) -> Result<Stage> {
        Self::valid(attempt)?;
        match raw & MASK {
            WRITABLE => Ok(Stage::Writable),
            PENDING if raw >> 2 == attempt => Ok(Stage::Pending),
            PENDING => Err(Error::Invalid),
            _ if attempt > raw >> 2 => Ok(Stage::Fresh),
            _ => Err(Error::Invalid),
        }
    }
    /// Call only after native admission and the core completion guard exist.
    pub fn begin(&self, attempt: u64) -> Result<()> {
        let raw = self.0.load(Ordering::Acquire);
        match Self::stage_raw(raw, attempt)? {
            Stage::Fresh => self.replace(raw, (attempt << 2) | PENDING)?,
            Stage::Pending => (),
            Stage::Writable => return Err(Error::Invalid),
        }
        Ok(())
    }
    /// Record a typed native refusal without changing observations.
    pub fn refuse(&self, attempt: u64) -> Result<()> {
        let raw = self.0.load(Ordering::Acquire);
        if Self::stage_raw(raw, attempt)? != Stage::Fresh {
            return Err(Error::Invalid);
        }
        self.replace(raw, (attempt << 2) | CANCELED)
    }
    pub fn check_confirmation(&self, attempt: u64) -> Result<()> {
        Self::confirmation(self.0.load(Ordering::Acquire), attempt)
    }
    fn confirmation(raw: u64, attempt: u64) -> Result<()> {
        Self::valid(attempt)?;
        if raw >> 2 == attempt && matches!(raw & MASK, PENDING | WRITABLE) {
            Ok(())
        } else {
            Err(Error::Invalid)
        }
    }
    pub fn confirm(&self, attempt: u64) -> Result<()> {
        let raw = self.0.load(Ordering::Acquire);
        Self::confirmation(raw, attempt)?;
        self.replace(raw, (attempt << 2) | WRITABLE)
    }
    pub fn cancel(&self, attempt: u64) -> Result<()> {
        let raw = self.0.load(Ordering::Acquire);
        Self::cancellation(raw, attempt)?;
        self.replace(raw, (attempt << 2) | CANCELED)
    }
    pub fn check_cancellation(&self, attempt: u64) -> Result<()> {
        Self::cancellation(self.0.load(Ordering::Acquire), attempt)
    }
    fn cancellation(raw: u64, attempt: u64) -> Result<()> {
        Self::valid(attempt)?;
        if raw >> 2 != attempt || !matches!(raw & MASK, PENDING | CANCELED) {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    /// Existing immediate local adoption remains irreversible. It cannot
    /// bypass a pending distributed round or be confirmed by an older ticket.
    pub fn activate(&self) -> Result<()> {
        let raw = self.0.load(Ordering::Acquire);
        if raw & MASK == PENDING {
            return Err(Error::Invalid);
        }
        self.replace(raw, WRITABLE)
    }
    fn replace(&self, old: u64, new: u64) -> Result<()> {
        self.0
            .compare_exchange(old, new, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|_| Error::Invalid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_round_is_read_only_until_exact_confirmation() {
        let s = State::default();
        assert_eq!(s.stage(1), Ok(Stage::Fresh));
        s.begin(1).unwrap();
        assert!(!s.is_writable());
        assert!(s.is_pending() && s.reserves_scope());
        assert_eq!(s.stage(1), Ok(Stage::Pending));
        assert_eq!(s.begin(2), Err(Error::Invalid));
        assert_eq!(s.activate(), Err(Error::Invalid));
        assert_eq!(s.confirm(2), Err(Error::Invalid));
        s.confirm(1).unwrap();
        s.confirm(1).unwrap();
        assert!(s.is_writable() && !s.is_pending());
        assert_eq!(s.cancel(1), Err(Error::Invalid));
        assert_eq!(s.stage(2), Ok(Stage::Writable));
    }
    #[test]
    fn canceled_and_refused_rounds_cannot_recur_or_cancel_the_next_round() {
        let s = State::default();
        s.begin(3).unwrap();
        s.cancel(3).unwrap();
        s.cancel(3).unwrap();
        assert!(!s.reserves_scope());
        assert_eq!(s.begin(3), Err(Error::Invalid));
        assert_eq!(s.confirm(3), Err(Error::Invalid));
        s.refuse(4).unwrap();
        assert_eq!(s.begin(4), Err(Error::Invalid));
        s.begin(5).unwrap();
        assert_eq!(s.cancel(3), Err(Error::Invalid));
        assert_eq!(s.confirm(4), Err(Error::Invalid));
        assert!(s.is_pending());
        s.confirm(5).unwrap();
    }
    #[test]
    fn invalid_and_exhausted_numbers_preserve_the_active_round() {
        let s = State::default();
        assert_eq!(s.stage(0), Err(Error::Invalid));
        assert_eq!(s.begin(MAX_ATTEMPT + 1), Err(Error::Capacity));
        s.begin(MAX_ATTEMPT).unwrap();
        assert_eq!(s.cancel(u64::MAX), Err(Error::Capacity));
        assert!(s.is_pending());
        s.cancel(MAX_ATTEMPT).unwrap();
        assert_eq!(s.begin(MAX_ATTEMPT), Err(Error::Invalid));
        assert!(!s.reserves_scope());
    }
    #[test]
    fn immediate_activation_cannot_be_retracted_by_a_canceled_attempt() {
        let s = State::default();
        s.begin(8).unwrap();
        s.cancel(8).unwrap();
        s.activate().unwrap();
        assert_eq!(s.cancel(8), Err(Error::Invalid));
        assert_eq!(s.confirm(8), Err(Error::Invalid));
        assert_eq!(s.stage(9), Ok(Stage::Writable));
    }
}
