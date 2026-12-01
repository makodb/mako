//! Host admission epochs. A freeze publishes its immutable view before cutting
//! this domain. Work keeps a pin through storage cleanup and response retention.
use crate::protocol::verified::epochs::Epochs;
use crate::protocol::wire::{Error, ErrorCode, Result};
use parking_lot::Mutex;
use std::sync::Arc;

pub struct EpochDomain {
    state: Mutex<Epochs>,
}
pub struct Pin {
    domain: Arc<EpochDomain>,
    epoch: u64,
}
impl Default for EpochDomain {
    fn default() -> Self {
        Self {
            state: Mutex::new(Epochs::new(1).expect("initial admission epoch")),
        }
    }
}
impl EpochDomain {
    pub(crate) fn owns(&self, pin: &Pin) -> bool {
        std::ptr::eq(self, Arc::as_ptr(&pin.domain))
    }
    pub fn enter(self: &Arc<Self>) -> Pin {
        let mut state = self.state.lock();
        let epoch = state.enter().expect("admission pin count exhausted");
        Pin {
            domain: self.clone(),
            epoch,
        }
    }
    pub fn cut(&self) -> Result<u64> {
        let mut state = self.state.lock();
        state
            .cut()
            .ok_or_else(|| Error::new(ErrorCode::Capacity, "admission epoch exhausted"))
    }
    pub fn drained(&self, cut: u64) -> Result<bool> {
        let state = self.state.lock();
        state
            .drained(cut)
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "invalid epoch cut"))
    }
}
impl Pin {
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
}
impl Drop for Pin {
    fn drop(&mut self) {
        let mut state = self.domain.state.lock();
        assert!(state.release(self.epoch), "live admission pin");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cut_waits_for_all_prior_pins_but_not_new_arrivals() {
        let domain = Arc::new(EpochDomain::default());
        let first = domain.enter();
        let nested = domain.enter();
        let cut = domain.cut().unwrap();
        let new = domain.enter();
        drop(first);
        assert!(!domain.drained(cut).unwrap());
        drop(nested);
        assert!(domain.drained(cut).unwrap());
        let next = domain.cut().unwrap();
        assert!(!domain.drained(next).unwrap());
        drop(new);
        assert!(domain.drained(next).unwrap());
    }
    #[test]
    fn cut_never_wraps_or_accepts_future_epochs() {
        let domain = EpochDomain {
            state: Mutex::new(Epochs::new(u64::MAX).unwrap()),
        };
        assert!(domain.cut().is_err());
        assert!(domain.drained(0).is_err());
        assert!(domain.drained(u64::MAX).is_err());
    }
}
