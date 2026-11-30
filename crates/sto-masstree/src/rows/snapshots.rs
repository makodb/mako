//! Ownership policy for native Masstree publication cuts.
//! The native row owner supplies the physical clock and retention floor.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const MAX_VIEWS: usize = 128;

pub trait Clock: Send + Sync + std::fmt::Debug {
    fn publication(&self) -> u64;
    fn retain_from(&self, oldest: u64);
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Busy,
    Capacity,
    Fenced,
    Invalid,
}
type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, Default)]
struct State {
    next_view: u64,
    catalog: u64,
    writers: u64,
    installers: u64,
    fenced: bool,
    pins: BTreeMap<u64, u64>,
}
#[derive(Debug)]
pub struct Registry<C: Clock> {
    clock: C,
    state: Mutex<State>,
}
#[derive(Debug)]
pub struct Pin<C: Clock> {
    registry: Arc<Registry<C>>,
    id: u64,
    cut: u64,
    catalog: u64,
}
pub struct Writer<C: Clock> {
    registry: Arc<Registry<C>>,
    installing: bool,
    finished: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    pub captured: u64,
    pub current: u64,
    pub writers: u64,
}
impl<C: Clock> Registry<C> {
    pub fn new(clock: C) -> Arc<Self> {
        Arc::new(Self {
            clock,
            state: Mutex::new(State::default()),
        })
    }
    fn state(&self) -> Result<std::sync::MutexGuard<'_, State>> {
        let state = self.state.lock().map_err(|_| Error::Fenced)?;
        if state.fenced {
            return Err(Error::Fenced);
        }
        Ok(state)
    }
    pub fn new_table(&self) -> Result<u64> {
        let mut state = self.state()?;
        state.catalog = state.catalog.checked_add(1).ok_or(Error::Capacity)?;
        Ok(state.catalog)
    }
    pub fn capture(self: &Arc<Self>) -> Result<Arc<Pin<C>>> {
        let mut state = self.state()?;
        if state.installers != 0 {
            return Err(Error::Busy);
        }
        if state.pins.len() >= MAX_VIEWS {
            return Err(Error::Capacity);
        }
        let id = state.next_view.checked_add(1).ok_or(Error::Capacity)?;
        let cut = self.clock.publication();
        // MAX is the native retention sentinel; it must never identify a view.
        if cut == u64::MAX {
            return Err(Error::Capacity);
        }
        state.next_view = id;
        state.pins.insert(id, cut);
        self.clock.retain_from(*state.pins.values().min().unwrap());
        Ok(Arc::new(Pin {
            registry: Arc::clone(self),
            id,
            cut,
            catalog: state.catalog,
        }))
    }
    pub fn writer(self: &Arc<Self>) -> Result<Writer<C>> {
        let mut state = self.state()?;
        state.writers = state.writers.checked_add(1).ok_or(Error::Capacity)?;
        Ok(Writer {
            registry: Arc::clone(self),
            installing: false,
            finished: false,
        })
    }
    pub fn fence(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.fenced = true;
        }
    }
}
impl<C: Clock> Pin<C> {
    pub fn cut(&self) -> u64 {
        self.cut
    }
    pub fn permits_table(&self, created: u64) -> Result<bool> {
        let _state = self.registry.state()?;
        Ok(created != 0 && created <= self.catalog)
    }
    pub fn facts(&self) -> Result<Facts> {
        let state = self.registry.state()?;
        Ok(Facts {
            captured: self.cut,
            current: self.registry.clock.publication(),
            writers: state.writers,
        })
    }
}
impl<C: Clock> Drop for Pin<C> {
    fn drop(&mut self) {
        // Release retention even after fencing. Poison remains permanent.
        let mut state = self
            .registry
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        assert_eq!(state.pins.remove(&self.id), Some(self.cut));
        self.registry
            .clock
            .retain_from(state.pins.values().copied().min().unwrap_or(u64::MAX));
    }
}
impl<C: Clock> Writer<C> {
    pub fn fence(&self) {
        self.registry.fence();
    }
    pub fn start_install(&mut self) -> Result<()> {
        let mut state = self.registry.state()?;
        if self.installing {
            return Err(Error::Invalid);
        }
        state.installers = state.installers.checked_add(1).ok_or(Error::Capacity)?;
        self.installing = true;
        Ok(())
    }
    /// The caller must first confirm physical completion, including lock release.
    pub fn complete(mut self) {
        self.release();
        self.finished = true;
    }
    fn release(&mut self) {
        let mut state = self
            .registry
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state.writers = state.writers.checked_sub(1).expect("writer ownership");
        if self.installing {
            state.installers = state
                .installers
                .checked_sub(1)
                .expect("installation ownership");
        }
    }
}
impl<C: Clock> Drop for Writer<C> {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        if self.installing {
            // A dropped installation is not proof of physical completion.
            // Keep both counters, and refuse all future observations/admission.
            self.registry.fence();
        } else {
            self.release();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    #[derive(Debug, Default)]
    struct Native {
        publication: AtomicU64,
        floor: AtomicU64,
    }
    impl Clock for Arc<Native> {
        fn publication(&self) -> u64 {
            self.publication.load(Ordering::Acquire)
        }
        fn retain_from(&self, cut: u64) {
            self.floor.store(cut, Ordering::Release);
        }
    }
    fn setup() -> (Arc<Native>, Arc<Registry<Arc<Native>>>) {
        let clock = Arc::new(Native::default());
        clock.floor.store(u64::MAX, Ordering::Release);
        let registry = Registry::new(Arc::clone(&clock));
        (clock, registry)
    }
    fn publish(clock: &Native) {
        clock.publication.fetch_add(1, Ordering::AcqRel);
    }
    #[test]
    fn old_view_survives_a_partial_install_but_new_capture_waits() {
        let (clock, registry) = setup();
        let old = registry.capture().unwrap();
        let mut writer = registry.writer().unwrap();
        writer.start_install().unwrap();
        publish(&clock);
        assert!(matches!(registry.capture(), Err(Error::Busy)));
        assert_eq!(old.cut(), 0);
        assert_eq!(
            old.facts().unwrap(),
            Facts {
                captured: 0,
                current: 1,
                writers: 1
            }
        );
        publish(&clock);
        writer.complete();
        assert_eq!(
            old.facts().unwrap(),
            Facts {
                captured: 0,
                current: 2,
                writers: 0
            }
        );
        assert_eq!(registry.capture().unwrap().cut(), 2);
    }
    #[test]
    fn pending_writers_allow_capture_but_prevent_certification() {
        let (_clock, registry) = setup();
        let writer = registry.writer().unwrap();
        let view = registry.capture().unwrap();
        assert_eq!(
            view.facts().unwrap(),
            Facts {
                captured: 0,
                current: 0,
                writers: 1
            }
        );
        writer.complete();
        assert_eq!(
            view.facts().unwrap(),
            Facts {
                captured: 0,
                current: 0,
                writers: 0
            }
        );
    }
    #[test]
    fn concurrent_installers_keep_admission_closed_until_both_finish() {
        let (clock, registry) = setup();
        let mut a = registry.writer().unwrap();
        let mut b = registry.writer().unwrap();
        a.start_install().unwrap();
        b.start_install().unwrap();
        publish(&clock);
        b.complete();
        assert!(matches!(registry.capture(), Err(Error::Busy)));
        publish(&clock);
        a.complete();
        assert_eq!(registry.capture().unwrap().cut(), 2);
    }
    #[test]
    fn abandoned_installation_fences_old_views_and_new_operations() {
        let (clock, registry) = setup();
        let view = registry.capture().unwrap();
        let mut writer = registry.writer().unwrap();
        writer.start_install().unwrap();
        publish(&clock);
        drop(writer);
        assert_eq!(view.facts(), Err(Error::Fenced));
        assert!(matches!(registry.capture(), Err(Error::Fenced)));
        assert!(matches!(registry.writer(), Err(Error::Fenced)));
        assert_eq!(registry.new_table(), Err(Error::Fenced));
        drop(view);
        assert_eq!(clock.floor.load(Ordering::Acquire), u64::MAX);
    }
    #[test]
    fn clones_share_capacity_and_retention_advances_only_after_last_owner() {
        let (clock, registry) = setup();
        let first = registry.capture().unwrap();
        let clone = Arc::clone(&first);
        let mut writer = registry.writer().unwrap();
        writer.start_install().unwrap();
        publish(&clock);
        writer.complete();
        let later = (1..MAX_VIEWS)
            .map(|_| registry.capture().unwrap())
            .collect::<Vec<_>>();
        assert!(matches!(registry.capture(), Err(Error::Capacity)));
        drop(first);
        assert_eq!(clock.floor.load(Ordering::Acquire), 0);
        assert!(matches!(registry.capture(), Err(Error::Capacity)));
        drop(clone);
        assert_eq!(clock.floor.load(Ordering::Acquire), 1);
        let extra = registry.capture().unwrap();
        drop(later);
        drop(extra);
        assert_eq!(clock.floor.load(Ordering::Acquire), u64::MAX);
    }
    #[test]
    fn empty_completion_does_not_publish_and_late_tables_stay_outside_the_view() {
        let (_clock, registry) = setup();
        let original = registry.new_table().unwrap();
        let view = registry.capture().unwrap();
        registry.writer().unwrap().complete();
        let late = registry.new_table().unwrap();
        assert!(view.permits_table(original).unwrap());
        assert!(!view.permits_table(late).unwrap());
        assert!(!view.permits_table(0).unwrap());
        assert_eq!(
            view.facts().unwrap(),
            Facts {
                captured: 0,
                current: 0,
                writers: 0
            }
        );
        assert!(registry.capture().unwrap().permits_table(late).unwrap());
    }
    #[test]
    fn counters_exhaust_without_reusing_identity_or_retention_sentinel() {
        let (clock, registry) = setup();
        registry.state.lock().unwrap().next_view = u64::MAX;
        assert!(matches!(registry.capture(), Err(Error::Capacity)));
        assert_eq!(clock.floor.load(Ordering::Acquire), u64::MAX);
        registry.state.lock().unwrap().next_view = 0;
        clock.publication.store(u64::MAX, Ordering::Release);
        assert!(matches!(registry.capture(), Err(Error::Capacity)));
        registry.state.lock().unwrap().catalog = u64::MAX;
        assert_eq!(registry.new_table(), Err(Error::Capacity));
    }
    #[test]
    fn writer_completion_and_capture_have_no_unprotected_gap() {
        let (clock, registry) = setup();
        let mut writer = registry.writer().unwrap();
        writer.start_install().unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        std::thread::scope(|scope| {
            let barrier2 = Arc::clone(&barrier);
            let clock2 = Arc::clone(&clock);
            scope.spawn(move || {
                publish(&clock2);
                barrier2.wait();
                writer.complete();
            });
            barrier.wait();
            match registry.capture() {
                Ok(view) => assert_eq!(view.cut(), 1),
                Err(Error::Busy) => (),
                _ => panic!("unexpected capture result"),
            }
        });
        assert_eq!(registry.capture().unwrap().cut(), 1);
    }
}
