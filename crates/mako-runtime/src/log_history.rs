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

    pub(super) fn apply_history(
        &self,
        gate: &mut parking_lot::MutexGuard<'_, Gate>,
        p: Position,
        shared: Position,
        entry: OrderedEntry<'_>,
        payload: &[u8],
    ) -> Result<()> {
        let retained = Retained::decode(payload).map_err(ownership::corrupt)?;
        // A former leader may still be verifying the rows of a local
        // Complete. Its successor can order a cutoff immediately after
        // that record. Let publish take the gate and finish the install
        // before changing either the floor or the reservation epoch.
        if retained.cutoff > self.persistent.history_mark().0 {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !self.persistent.history_idle() {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    // A stale reservation can itself need a later log entry.
                    // As for a non-local Prepare on leadership change, recover
                    // the committed prefix without retaining the old worker.
                    return Err(storage(
                        "leadership changed with active row reservations; recovery required",
                    ));
                }
                // Direct storage workers have no runtime permit to signal.
                self.idle
                    .wait_for(gate, left.min(Duration::from_millis(10)));
                self.ensure(gate)?;
            }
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
            index.history.cutoff,
            retained.cutoff,
            index.oldest_unfinished(),
        ) {
            return Err(ownership::corrupt(
                "invalid history cutoff or unfinished vote",
            ));
        }
        self.flush_locked(gate, index.position.into())?;
        change.history = Some(retained);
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

    /// Serialize with snapshot registration and the first-vote barrier.
    /// Drop the application gate before proposing (the singleton can call
    /// our apply method inline). The admission guard is never used by apply.
    pub(super) fn propose_history(&self, settings: Option<HistoryOptions>) -> Result<()> {
        let _admission = self.admission.write();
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
                let Some(next) = state.history.advance(term, index.oldest_unfinished()) else {
                    return Ok(());
                };
                next
            };
            if retained == index.history {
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

impl Log<Mode> {
    fn advance(&self, store: &Store, waiting: &mut Option<u64>) -> Result<()> {
        let binding = self
            .binding
            .get()
            .ok_or_else(|| storage("log not started"))?;
        let (status, clock) = self.history_status()?;
        // Once all existing writes are covered, a new log entry cannot
        // release any more versions. Do not grow an idle journal indefinitely.
        if !crate::history::due(status, clock) {
            return Ok(());
        }
        if let Some(cut) = *waiting {
            if !store.epochs.drained(cut)? {
                return Ok(());
            }
            *waiting = None;
        }
        let state = &binding.state;
        // Leave log admission open to participants completing earlier work.
        // Queue new coordinators while current permits drain, including on a
        // continuously busy disk. Avoid a new quorum barrier on every poll.
        let Some(_pause) = store.coordinators.try_write_for(Duration::from_millis(100)) else {
            return Ok(());
        };
        let mut gate = state.gate.lock();
        if gate.active != 0 {
            let limit = Duration::from_millis(250) * gate.active.min(8) as u32;
            state
                .idle
                .wait_while_for(&mut gate, |g| g.active != 0, limit);
            if gate.active != 0 {
                // A long-lived transaction should block reclamation without
                // causing the same pause for other clients every second.
                drop(gate);
                *waiting = Some(store.epochs.cut()?);
                return Ok(());
            }
        }
        drop(gate);
        // Recheck permits and reservations under exclusive admission.
        self.propose_history(None)
    }
}

/// Followers only flush cold memtables. File selection and rewriting use
/// RocksDB's background compaction scheduler at the already-installed low.
pub(crate) struct Collector {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Collector {
    pub fn start(store: &Arc<Store>, log: &Arc<Log<Mode>>) -> Result<Self> {
        let (stop, receive) = mpsc::channel();
        let store = Arc::downgrade(store);
        let log = Arc::downgrade(log);
        let thread = std::thread::Builder::new()
            .name("mako-history".into())
            .spawn(move || {
                let mut waiting = None;
                let mut flushed = MakoTimestamp::ZERO;
                let mut last = Instant::now();
                while matches!(
                    receive.recv_timeout(Duration::from_secs(1)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    let (Some(store), Some(log)) = (store.upgrade(), log.upgrade()) else {
                        break;
                    };
                    if let Err(e) = log.advance(&store, &mut waiting) {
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
                    // Cold memtables might never fill. Hand those to the native
                    // scheduler too, without a periodic whole-database rewrite.
                    if cutoff > flushed && last.elapsed() >= Duration::from_secs(3600) {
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
