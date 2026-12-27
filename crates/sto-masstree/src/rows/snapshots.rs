//! Ownership policy for native Masstree publication cuts.
//! The native row owner supplies the physical clock and retention floor.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

pub const MAX_VIEWS: usize = 128;
const LANES: usize = 64;
const CAPTURING: u8 = 1;
const FENCED: u8 = 2;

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
    pins: BTreeMap<u64, u64>,
}
#[derive(Debug, Default)]
struct Gate(AtomicU8);
impl Gate {
    fn check(&self) -> Result<()> {
        if self.0.load(Ordering::SeqCst) & FENCED != 0 {
            Err(Error::Fenced)
        } else {
            Ok(())
        }
    }
    fn fence(&self) {
        self.0.fetch_or(FENCED, Ordering::SeqCst);
    }
}
// Owners sharing a lane share counts, never identities or native row state.
// Retaining a Writer touches this lane's Arc count, not one global Arc count.
#[repr(align(128))]
#[derive(Debug)]
struct Lane {
    writers: AtomicU64,
    installers: AtomicU64,
    gate: Arc<Gate>,
}
#[derive(Debug)]
pub struct Registry<C: Clock> {
    clock: C,
    state: Mutex<State>,
    gate: Arc<Gate>,
    lanes: [Arc<Lane>; LANES],
}
#[derive(Debug)]
pub struct Pin<C: Clock> {
    registry: Arc<Registry<C>>,
    id: u64,
    cut: u64,
    catalog: u64,
}
pub struct Writer {
    lane: Arc<Lane>,
    installing: bool,
    finished: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    pub captured: u64,
    pub current: u64,
    pub writers: u64,
}
struct Capture<'a>(&'a Gate);
impl Drop for Capture<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.fence();
        }
        self.0 .0.fetch_and(!CAPTURING, Ordering::SeqCst);
    }
}
struct FenceOnPanic<'a>(&'a Gate);
impl Drop for FenceOnPanic<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.fence();
        }
    }
}
fn increment(count: &AtomicU64) -> Result<()> {
    count
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |old| old.checked_add(1))
        .map(|_| ())
        .map_err(|_| Error::Capacity)
}
impl<C: Clock> Registry<C> {
    pub fn new(clock: C) -> Arc<Self> {
        let gate = Arc::new(Gate::default());
        Arc::new(Self {
            clock,
            state: Mutex::new(State::default()),
            lanes: std::array::from_fn(|_| {
                Arc::new(Lane {
                    writers: AtomicU64::new(0),
                    installers: AtomicU64::new(0),
                    gate: Arc::clone(&gate),
                })
            }),
            gate,
        })
    }
    fn state(&self) -> Result<std::sync::MutexGuard<'_, State>> {
        self.gate.check()?;
        let state = self.state.lock().map_err(|_| {
            self.gate.fence();
            Error::Fenced
        })?;
        self.gate.check()?;
        Ok(state)
    }
    pub fn new_table(&self) -> Result<u64> {
        let mut state = self.state()?;
        state.catalog = state.catalog.checked_add(1).ok_or(Error::Capacity)?;
        Ok(state.catalog)
    }
    pub fn capture(self: &Arc<Self>) -> Result<Arc<Pin<C>>> {
        let mut state = self.state()?;
        self.gate
            .0
            .compare_exchange(0, CAPTURING, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|_| Error::Fenced)?;
        let _capture = Capture(&self.gate);
        // Together with start_install's increment-then-check, SeqCst prevents
        // both sides from missing each other's admission announcement.
        if self
            .lanes
            .iter()
            .any(|lane| lane.installers.load(Ordering::SeqCst) != 0)
        {
            return Err(Error::Busy);
        }
        if state.pins.len() >= MAX_VIEWS {
            return Err(Error::Capacity);
        }
        let id = state.next_view.checked_add(1).ok_or(Error::Capacity)?;
        let cut = self.clock.publication();
        if cut == u64::MAX {
            return Err(Error::Capacity);
        }
        state.next_view = id;
        state.pins.insert(id, cut);
        // Installers remain excluded until the native retention floor is set.
        self.clock.retain_from(*state.pins.values().min().unwrap());
        Ok(Arc::new(Pin {
            registry: Arc::clone(self),
            id,
            cut,
            catalog: state.catalog,
        }))
    }
    pub fn writer(&self, owner: u32) -> Result<Writer> {
        self.gate.check()?;
        let lane = &self.lanes[owner as usize % LANES];
        increment(&lane.writers)?;
        let writer = Writer {
            lane: Arc::clone(lane),
            installing: false,
            finished: false,
        };
        self.gate.check()?;
        Ok(writer)
    }
    pub fn fence(&self) {
        self.gate.fence();
    }
    pub fn check(&self) -> Result<()> {
        self.gate.check()
    }
}
impl<C: Clock> Pin<C> {
    pub fn cut(&self) -> u64 {
        self.cut
    }
    pub fn permits_table(&self, created: u64) -> Result<bool> {
        self.registry.gate.check()?;
        Ok(created != 0 && created <= self.catalog)
    }
    pub fn facts(&self) -> Result<Facts> {
        self.registry.gate.check()?;
        let _panic = FenceOnPanic(&self.registry.gate);
        let mut writers = 0_u64;
        // Writer counts precede the native clock read. Missing a new writer
        // therefore still observes its publication, or precedes its install.
        for lane in &self.registry.lanes {
            writers = writers
                .checked_add(lane.writers.load(Ordering::SeqCst))
                .ok_or(Error::Capacity)?;
        }
        let current = self.registry.clock.publication();
        self.registry.gate.check()?;
        Ok(Facts {
            captured: self.cut,
            current,
            writers,
        })
    }
}
impl<C: Clock> Drop for Pin<C> {
    fn drop(&mut self) {
        let _panic = FenceOnPanic(&self.registry.gate);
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
impl Writer {
    pub fn fence(&self) {
        self.lane.gate.fence();
    }
    pub fn start_install(&mut self) -> Result<()> {
        if self.installing {
            return Err(Error::Invalid);
        }
        loop {
            self.lane.gate.check()?;
            increment(&self.lane.installers)?;
            let gate = self.lane.gate.0.load(Ordering::SeqCst);
            if gate == 0 {
                self.installing = true;
                return Ok(());
            }
            self.lane.installers.fetch_sub(1, Ordering::SeqCst);
            if gate & FENCED != 0 {
                return Err(Error::Fenced);
            }
            // Capture is short and bounded. An irrevocable writer must wait
            // for its floor publication rather than report a spurious Busy.
            while self.lane.gate.0.load(Ordering::SeqCst) == CAPTURING {
                std::thread::yield_now();
            }
        }
    }
    /// The caller must first confirm physical completion, including lock release.
    pub fn complete(mut self) {
        self.release();
        self.finished = true;
    }
    fn release(&mut self) {
        if self.installing {
            assert_ne!(
                self.lane.installers.fetch_sub(1, Ordering::SeqCst),
                0,
                "installation ownership"
            );
        }
        assert_ne!(
            self.lane.writers.fetch_sub(1, Ordering::SeqCst),
            0,
            "writer ownership"
        );
    }
}
impl Drop for Writer {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        if self.installing {
            // A dropped installation is not proof of physical completion.
            self.lane.gate.fence();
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
        let mut writer = registry.writer(0).unwrap();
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
        let writer = registry.writer(0).unwrap();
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
        let mut a = registry.writer(0).unwrap();
        let mut b = registry.writer(0).unwrap();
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
        let mut writer = registry.writer(0).unwrap();
        writer.start_install().unwrap();
        publish(&clock);
        drop(writer);
        assert_eq!(view.facts(), Err(Error::Fenced));
        assert!(matches!(registry.capture(), Err(Error::Fenced)));
        assert!(matches!(registry.writer(0), Err(Error::Fenced)));
        assert_eq!(registry.new_table(), Err(Error::Fenced));
        drop(view);
        assert_eq!(clock.floor.load(Ordering::Acquire), u64::MAX);
    }
    #[test]
    fn clones_share_capacity_and_retention_advances_only_after_last_owner() {
        let (clock, registry) = setup();
        let first = registry.capture().unwrap();
        let clone = Arc::clone(&first);
        let mut writer = registry.writer(0).unwrap();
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
        registry.writer(0).unwrap().complete();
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
        let mut writer = registry.writer(0).unwrap();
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
    #[test]
    fn independent_owner_lanes_share_capture_without_a_global_writer_counter() {
        let (clock, registry) = setup();
        let old = registry.capture().unwrap();
        let mut writers: Vec<_> = (0..8)
            .map(|owner| registry.writer(owner).unwrap())
            .collect();
        assert_eq!(old.facts().unwrap().writers, 8);
        for writer in &mut writers {
            writer.start_install().unwrap();
        }
        assert!(matches!(registry.capture(), Err(Error::Busy)));
        while let Some(writer) = writers.pop() {
            publish(&clock);
            writer.complete();
            assert_eq!(old.facts().unwrap().writers, writers.len() as u64);
            if !writers.is_empty() {
                assert!(matches!(registry.capture(), Err(Error::Busy)));
            }
        }
        assert_eq!(registry.capture().unwrap().cut(), 8);
    }

    #[test]
    fn installer_waits_until_capture_publishes_the_retention_floor() {
        use std::sync::mpsc;
        use std::time::Duration;
        #[derive(Debug)]
        struct PausingClock {
            native: Arc<Native>,
            pause: Mutex<Option<(mpsc::SyncSender<()>, mpsc::Receiver<()>)>>,
        }
        impl Clock for Arc<PausingClock> {
            fn publication(&self) -> u64 {
                self.native.publication()
            }
            fn retain_from(&self, oldest: u64) {
                if let Some((entered, resume)) = self.pause.lock().unwrap().take() {
                    entered.send(()).unwrap();
                    resume.recv_timeout(Duration::from_secs(10)).unwrap();
                }
                self.native.retain_from(oldest);
            }
        }
        let native = Arc::new(Native::default());
        native.floor.store(u64::MAX, Ordering::Release);
        let (entered, observed) = mpsc::sync_channel(0);
        let (resume, resumed) = mpsc::sync_channel(0);
        let clock = Arc::new(PausingClock {
            native: Arc::clone(&native),
            pause: Mutex::new(Some((entered, resumed))),
        });
        let registry = Registry::new(clock);
        let mut writer = registry.writer(7).unwrap();
        let (started, installed) = mpsc::sync_channel(1);
        std::thread::scope(|scope| {
            let capture = scope.spawn(|| registry.capture().unwrap());
            observed.recv_timeout(Duration::from_secs(10)).unwrap();
            let install = scope.spawn(|| {
                writer.start_install().unwrap();
                // Native publication is allowed only after the floor is set.
                assert_eq!(native.floor.load(Ordering::Acquire), 0);
                started.send(()).unwrap();
                publish(&native);
                writer.complete();
            });
            assert!(matches!(
                installed.recv_timeout(Duration::from_millis(50)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
            resume.send(()).unwrap();
            let view = capture.join().unwrap();
            installed.recv_timeout(Duration::from_secs(10)).unwrap();
            install.join().unwrap();
            assert_eq!(view.cut(), 0);
            assert_eq!(
                view.facts().unwrap(),
                Facts {
                    captured: 0,
                    current: 1,
                    writers: 0
                }
            );
            assert_eq!(registry.capture().unwrap().cut(), 1);
        });
    }

    #[test]
    fn capture_unwind_fences_admission_and_clears_its_gate() {
        #[derive(Debug)]
        struct PanickingClock;
        impl Clock for PanickingClock {
            fn publication(&self) -> u64 {
                panic!("injected capture clock panic")
            }
            fn retain_from(&self, _: u64) {
                unreachable!()
            }
        }
        let registry = Registry::new(PanickingClock);
        let mut writer = registry.writer(3).unwrap();
        assert!(std::panic::catch_unwind(|| registry.capture()).is_err());
        assert_eq!(registry.gate.0.load(Ordering::SeqCst), FENCED);
        assert_eq!(writer.start_install(), Err(Error::Fenced));
        assert!(matches!(registry.writer(4), Err(Error::Fenced)));
        assert_eq!(registry.new_table(), Err(Error::Fenced));
        drop(writer);
        assert_eq!(registry.lanes[3].writers.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn final_pin_release_panic_fences_writers_that_do_not_lock_metadata() {
        #[derive(Debug)]
        struct FailingRelease;
        impl Clock for FailingRelease {
            fn publication(&self) -> u64 {
                0
            }
            fn retain_from(&self, oldest: u64) {
                assert_ne!(oldest, u64::MAX, "injected release panic");
            }
        }
        let registry = Registry::new(FailingRelease);
        let pin = registry.capture().unwrap();
        assert!(std::panic::catch_unwind(|| drop(pin)).is_err());
        assert!(matches!(registry.writer(5), Err(Error::Fenced)));
        assert!(matches!(registry.capture(), Err(Error::Fenced)));
    }

    #[test]
    fn lane_counters_and_fact_totals_never_wrap() {
        let (_, registry) = setup();
        let pin = registry.capture().unwrap();
        registry.lanes[0].writers.store(u64::MAX, Ordering::SeqCst);
        assert!(matches!(registry.writer(0), Err(Error::Capacity)));
        registry.lanes[1].writers.store(1, Ordering::SeqCst);
        assert_eq!(pin.facts(), Err(Error::Capacity));
        registry.lanes[0].writers.store(0, Ordering::SeqCst);
        registry.lanes[1].writers.store(0, Ordering::SeqCst);
        let mut writer = registry.writer(2).unwrap();
        registry.lanes[2]
            .installers
            .store(u64::MAX, Ordering::SeqCst);
        assert_eq!(writer.start_install(), Err(Error::Capacity));
        assert!(!writer.installing);
        registry.lanes[2].installers.store(0, Ordering::SeqCst);
        writer.complete();
        assert_eq!(pin.facts().unwrap().writers, 0);
    }
}
