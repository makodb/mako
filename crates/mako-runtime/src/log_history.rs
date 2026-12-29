//! A history change occupies an ordinary ordered position. No local time,
//! snapshot table or lease duration participates in follower apply or replay.
use super::*;
use crate::history::Retained;
use sto_core::clock::MakoTimestamp;
use wire::{HistoryOptions, HistoryStatus, HistoryWindow};

impl State {
    /// This includes the original worker's reservation between a durable
    /// Complete record and the worker's own installation.
    fn history_busy(&self, gate: &Gate) -> bool {
        gate.active != 0 || !gate.pending.is_empty() || !self.persistent.history_idle()
    }

    /// A successor can order cleanup immediately after Complete. The local
    /// worker might still need to verify the exact rows at their original
    /// time. Let publish take the gate before changing the floor or swapping
    /// the generation. A swap must drain runtime permits as well.
    pub(super) fn wait_for_install(
        &self,
        gate: &mut parking_lot::MutexGuard<'_, Gate>,
        replacing: bool,
    ) -> Result<()> {
        // Five seconds is shorter than a participant RPC. Allow even a
        // worker delayed through the 30 s idle interval to resume. A stale
        // reservation may itself need a later log entry, so waiting forever
        // would deadlock apply and shutdown. Recover *before* crossing it.
        let deadline = Instant::now() + Duration::from_secs(60);
        while !self.persistent.history_idle() || (replacing && gate.active != 0) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(storage(
                    "leadership changed with active row reservations or transactions; recovery required",
                ));
            }
            // Direct storage workers have no runtime permit to signal.
            self.idle
                .wait_for(gate, left.min(Duration::from_millis(50)));
            self.ensure(gate)?;
        }
        Ok(())
    }

    pub(super) fn apply_history(
        &self,
        gate: &mut parking_lot::MutexGuard<'_, Gate>,
        p: Position,
        shared: Position,
        entry: OrderedEntry<'_>,
        payload: &[u8],
    ) -> Result<()> {
        let retained = Retained::decode(payload).map_err(ownership::corrupt)?;
        if retained.cutoff > self.persistent.history_mark().0 {
            self.wait_for_install(gate, false)?;
        }
        let mut index = self.index.lock();
        let mut change = index.no_op(
            p.into(),
            index.ordered_fingerprint(p.into(), shared, entry)?,
        )?;
        if change.position.index <= index.position.index {
            return Ok(());
        }
        if !sto_rocksdb::history::accept_cutoff(
            index.history.record.cutoff,
            retained.cutoff,
            index.oldest_unfinished(),
        ) {
            return Err(ownership::corrupt(
                "invalid history cutoff or unfinished vote",
            ));
        }
        self.flush_locked(gate, index.position.into())?;
        change.history = Some(crate::history::SavedHistory {
            record: retained,
            position: p,
            previous: index.predecessor(p.into())?,
            digest: change.fingerprint(),
        });
        self.persistent
            .apply_history(
                change.position.into(),
                change.fingerprint(),
                retained.cutoff,
                &change.metadata()?,
            )
            .map_err(engine)?;
        index.publish(change);
        self.history.apply(retained);
        gate.history_pending = None;
        Ok(())
    }
}

/// Called only after this term's read barrier. An unknown proposal might
/// still apply in its term. A later term's committed prefix settles its fate.
pub(super) fn check_pending(gate: &mut Gate, term: u64) -> Result<()> {
    if let Some(earlier) = gate.history_pending {
        if earlier >= term {
            return Err(Error::new(
                ErrorCode::Busy,
                "history proposal still outstanding",
            ));
        }
        gate.history_pending = None;
    }
    Ok(())
}

impl<C: Into<Mode>> Log<C> {
    pub(super) fn history_status(&self) -> Result<(HistoryStatus, MakoTimestamp)> {
        let binding = self
            .binding
            .get()
            .ok_or_else(|| storage("log not started"))?;
        let status = binding.host.status();
        let state = &binding.state;
        let gate = state.gate.lock();
        let index = state.index.lock();
        let mut report = state.history.status(
            status.is_leader,
            status.term,
            index.oldest_unfinished(),
            state.history_busy(&gate),
        );
        // The row clock is a scheduling hint. Do not stall publication
        // on a cold metadata read. The proposal rechecks all protections.
        drop(index);
        drop(gate);
        let clock = if status.is_leader && report.window != HistoryWindow::KeepAll {
            state.persistent.history_clock().map_err(engine)?
        } else {
            report.cutoff
        };
        if report.held_by == wire::HistoryLimit::Window && clock <= report.cutoff {
            report.held_by = wire::HistoryLimit::CaughtUp;
        }
        Ok((report, clock))
    }

    /// Do the potentially slow quorum round before pausing any clients.
    /// Recheck leadership under exclusive admission before using this term.
    pub(super) fn history_barrier(&self) -> Result<u64> {
        let binding = self
            .binding
            .get()
            .ok_or_else(|| storage("log not started"))?;
        if !matches!(binding.scope, Scope::Single(_)) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "database group history settings unavailable",
            ));
        }
        let status = binding.host.status();
        let term = status.term;
        if !status.is_leader || status.failure.is_some() {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "only the leader can change history",
            ));
        }
        binding
            .host
            .read_barrier(term, self.timeout)
            .map_err(|e| Error::new(ErrorCode::RouteChanged, e.to_string()))?;
        Ok(term)
    }

    /// Serialize with snapshot registration and the first-vote barrier.
    /// Drop the application gate before proposing (the singleton can call
    /// our apply method inline). The admission guard is never used by apply.
    pub(super) fn propose_history(
        &self,
        term: u64,
        settings: Option<HistoryOptions>,
    ) -> Result<()> {
        let _admission = self.admission.write();
        let binding = self
            .binding
            .get()
            .ok_or_else(|| storage("log not started"))?;
        let status = binding.host.status();
        if !status.is_leader || status.term != term || status.failure.is_some() {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "history authority changed",
            ));
        }
        let state = &binding.state;
        let bytes = {
            let mut gate = state.gate.lock();
            state.ensure(&gate)?;
            check_pending(&mut gate, term)?;
            // The current-term read barrier covered every older proposal
            // that can still commit. A discarded, timed-out Prepare must
            // not pin cleanup forever when this node regains leadership.
            gate.pending.retain(|_, (proposed, _)| *proposed >= term);
            let index = state.index.lock();
            let retained = if let Some(options) = settings {
                state.history.change(options)?
            } else {
                if state.history_busy(&gate) {
                    return Err(Error::new(
                        ErrorCode::Busy,
                        "waiting for active transactions",
                    ));
                }
                let Some(next) = state.history.advance(
                    term,
                    index.oldest_unfinished(),
                    std::time::SystemTime::now(),
                ) else {
                    return Ok(());
                };
                next
            };
            if retained == index.history.record {
                return Ok(());
            }
            let command = retained.command()?;
            gate.history_pending = Some(term);
            command
        };
        let proposal = binding.host.propose(term, bytes).map_err(|e| {
            if !matches!(e, raft_host::AdmissionError::Unknown) {
                state.gate.lock().history_pending = None;
            }
            Error::new(ErrorCode::Unknown, format!("history admission: {e:?}"))
        })?;
        match proposal.wait(self.timeout) {
            ProposalStatus::Applied => Ok(()),
            ProposalStatus::Discarded => {
                state.gate.lock().history_pending = None;
                Err(Error::new(
                    ErrorCode::RouteChanged,
                    "history command discarded",
                ))
            }
            _ => Err(Error::new(
                ErrorCode::Unknown,
                "history outcome unknown; inspect status",
            )),
        }
    }
}

#[derive(Default)]
struct Drain {
    earlier: Option<u64>,
    previous_position: Option<u64>,
}

impl Log<Mode> {
    fn advance(&self, store: &Store, drain: &mut Drain) -> Result<()> {
        let binding = self
            .binding
            .get()
            .ok_or_else(|| storage("log not started"))?;
        let (status, clock) = self.history_status()?;
        // Once all existing writes are covered, a new log entry cannot
        // release any more versions. Do not grow an idle journal indefinitely.
        if !crate::history::due(status, clock) {
            *drain = Drain::default();
            return Ok(());
        }
        let state = &binding.state;
        // First observe a generation without pausing anyone. An idle
        // transaction can take minutes to finish. Only try to drain a
        // moving stream of new work after the initial permits are gone.
        if state.gate.lock().active != 0 {
            let Some(cut) = drain.earlier else {
                drain.earlier = Some(store.epochs.cut()?);
                return Ok(());
            };
            if !store.epochs.drained(cut)? {
                return Ok(());
            }
        } else if !state.persistent.history_idle() {
            return Ok(());
        }
        let term = self.history_barrier()?;
        // Keep participant admission open so earlier work can finish.
        // Only new coordinators need to queue for the final drain.
        let Some(_pause) = store.coordinators.try_write_for(Duration::from_millis(100)) else {
            return Ok(());
        };
        let mut gate = state.gate.lock();
        if gate.active != 0 {
            if drain.earlier.is_none() {
                drop(gate);
                drain.earlier = Some(store.epochs.cut()?);
                return Ok(());
            }
            // Permit turnover alone does not mean a batch is finishing.
            // Check for real progress before extending the pause. Allow
            // a slow synced write a longer slice on the next attempt.
            let mut position = state.index.lock().position.index;
            let mut slice = if drain.previous_position.is_some_and(|p| p < position) {
                Duration::from_millis(100)
            } else {
                Duration::from_millis(25)
            };
            let deadline = Instant::now() + Duration::from_millis(250) * gate.active.min(8) as u32;
            while gate.active != 0 {
                let before = gate.active;
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                state
                    .idle
                    .wait_while_for(&mut gate, |g| g.active != 0, slice.min(left));
                let next = state.index.lock().position.index;
                if gate.active >= before && next == position {
                    break;
                }
                position = next;
                slice = Duration::from_millis(100);
            }
            if gate.active != 0 {
                // A long-lived transaction should block reclamation without
                // causing the same pause for other clients every second.
                drop(gate);
                drain.earlier = Some(store.epochs.cut()?);
                drain.previous_position = Some(position);
                return Ok(());
            }
        }
        drop(gate);
        // Recheck permits and reservations under exclusive admission.
        *drain = Drain::default();
        self.propose_history(term, None)
    }
}

/// Only the leader proposes. All replicas install the applied low and flush
/// cold memtables. RocksDB selects and rewrites files in the background.
pub(crate) struct Collector {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Collector {
    pub fn start(
        store: &Arc<Store>,
        log: &Arc<Log<Mode>>,
        flush_interval: Duration,
    ) -> Result<Self> {
        #[cfg(all(test, feature = "rocksdb-engine"))]
        startup::timer_start("mako-history")?;
        let (stop, receive) = mpsc::channel();
        let store = Arc::downgrade(store);
        let log = Arc::downgrade(log);
        let thread = std::thread::Builder::new()
            .name("mako-history".into())
            .spawn(move || {
                let mut drain = Drain::default();
                let mut installed = MakoTimestamp::ZERO;
                let mut flushed = MakoTimestamp::ZERO;
                let mut last = Instant::now();
                while matches!(
                    receive.recv_timeout(Duration::from_secs(1)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    let (Some(store), Some(log)) = (store.upgrade(), log.upgrade()) else {
                        break;
                    };
                    if let Err(e) = log.advance(&store, &mut drain) {
                        if !matches!(
                            e.code,
                            ErrorCode::Busy | ErrorCode::RouteChanged | ErrorCode::Unknown
                        ) {
                            store.fence(e);
                            break;
                        }
                    }
                    let Some(binding) = log.binding.get() else {
                        break;
                    };
                    let data = &binding.state.persistent;
                    let (cutoff, _) = data.history_mark();
                    // Both roles follow the same durable mark. Coalesce
                    // advances during a slow pass and never queue work.
                    if cutoff > installed {
                        if let Err(e) = data.refresh_history() {
                            store.fence(engine(e));
                            break;
                        }
                        installed = cutoff;
                    }
                    // Cold memtables might never fill. Hand those to the native
                    // scheduler too, without a periodic whole-database rewrite.
                    if cutoff > flushed && last.elapsed() >= flush_interval {
                        if let Err(e) = data.flush_history() {
                            store.fence(engine(e));
                            break;
                        }
                        flushed = cutoff;
                        last = Instant::now();
                    }
                }
            })
            .map_err(storage)?;
        Ok(Self {
            stop: Some(stop),
            thread: Some(thread),
        })
    }
}

impl Drop for Collector {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
