//! A history change occupies an ordinary ordered position. No local time,
//! snapshot table or lease duration participates in follower apply or replay.
use super::*;
use crate::history::Retained;
use wire::{HistoryOptions, HistoryStatus, HistoryWindow};

// A separate parent sends SIGKILL. Never run process exit handlers against
// live RocksDB workers in the middle of replay or a native history edit.
#[cfg(feature = "adoption-test-hooks")]
fn crash_step(point: &str) {
    if std::env::var("MAKO_HISTORY_CRASH_STEP").as_deref() == Ok(point) {
        let dir = std::env::var_os("MAKO_HISTORY_TEST_ROOT").expect("missing history test root");
        // The parent can send SIGKILL as soon as the marker is visible.
        // Publish it only after the exact step name has been written.
        let marker = Path::new(&dir).join("pending");
        std::fs::write(&marker, point).unwrap();
        std::fs::rename(marker, Path::new(&dir).join("ready")).unwrap();
        loop {
            std::thread::park();
        }
    }
}

impl Permit {
    /// A participant may finish after another shard has already installed
    /// the same 2PC decision. Exclude both submitted and durable votes until
    /// Complete is visible locally, then prevent a late first vote.
    pub(super) fn close_sharded_history(&self, at: MakoTimestamp) -> Result<()> {
        let mut gate = self.state.gate.lock();
        self.state.ensure(&gate)?;
        let index = self.state.index.lock();
        let pending = gate
            .pending
            .values()
            .filter(|p| p.term >= self.term)
            .filter_map(|p| p.vote)
            .min();
        if !sto_rocksdb::history::can_close(
            index.history.record.cutoff,
            at,
            pending,
            index.oldest_unfinished(),
        ) {
            return Err(Error::new(
                ErrorCode::SnapshotTooOld,
                "snapshot precedes this shard's history or overlaps an unfinished vote",
            ));
        }
        gate.closed = gate.closed.max(at);
        sto_core::clock::distributed::global_distributed().observe(at);
        Ok(())
    }
}

impl State {
    fn writer_epochs<'a>(&'a self, store: &'a Store) -> &'a Arc<crate::epoch::EpochDomain> {
        self.writer_epochs.as_ref().unwrap_or(&store.epochs)
    }

    fn installations_idle(&self) -> bool {
        sto_rocksdb::history::installations_idle(
            self.persistent.history_idle(),
            self.accelerated,
            self.engine.votes_idle(),
        )
    }

    /// This includes the original worker's reservation between a durable
    /// Complete record and the worker's own installation.
    fn history_busy(&self, gate: &Gate) -> bool {
        gate.active != 0 || !gate.pending.is_empty() || !self.installations_idle()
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
        while !self.installations_idle() || (replacing && gate.active != 0) {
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
        member: Option<u64>,
    ) -> Result<()> {
        let retained = Retained::decode(payload).map_err(ownership::corrupt)?;
        let advancing = retained.cutoff > self.persistent.history_mark().0;
        if advancing {
            #[cfg(feature = "adoption-test-hooks")]
            crash_step("ordered");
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
        #[cfg(feature = "adoption-test-hooks")]
        if advancing {
            crash_step("materialized");
        }
        change.history = Some(crate::history::SavedHistory {
            record: retained,
            position: p,
            route: member.map(|id| (id, shared.index)),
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
        #[cfg(feature = "adoption-test-hooks")]
        if advancing {
            crash_step("recorded");
        }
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
        let pending = gate.materialization.row_clock;
        drop(index);
        drop(gate);
        let clock = if status.is_leader && report.window != HistoryWindow::KeepAll {
            state
                .persistent
                .history_clock()
                .map_err(engine)?
                .max(pending)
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
            gate.pending.retain(|_, p| p.term >= term);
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
            let command = binding.route(retained.command()?);
            gate.history_pending = Some(term);
            command
        };
        let proposal = binding.host.propose(term, bytes, false).map_err(|e| {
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
        let writers = state.writer_epochs(store);
        if state.gate.lock().active != 0 {
            let Some(cut) = drain.earlier else {
                drain.earlier = Some(writers.cut()?);
                return Ok(());
            };
            if !writers.drained(cut)? {
                return Ok(());
            }
        } else if !state.installations_idle() {
            return Ok(());
        }
        let term = self.history_barrier()?;
        // Finish any existing Masstree batch before pausing coordinators.
        // Apply must still flush the last racing records through the exact
        // predecessor on each replica.
        if state.accelerated {
            state.flush()?;
        }
        // Queue new coordinators and the first request from each new
        // remote transaction. Ongoing participant traffic, including
        // Prepare and Complete, must still be able to finish.
        let Some(_pause) = store.coordinators.try_write_for(Duration::from_millis(100)) else {
            return Ok(());
        };
        let mut gate = state.gate.lock();
        if gate.active != 0 {
            if drain.earlier.is_none() {
                drop(gate);
                drain.earlier = Some(writers.cut()?);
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
                drain.earlier = Some(writers.cut()?);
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

#[cfg(all(test, feature = "rocksdb-engine"))]
#[test]
fn a_routed_history_reader_is_not_an_unfinished_writer() {
    let dir = tempfile::tempdir().unwrap();
    let log = Log::<Mode>::new(Duration::from_secs(5)).unwrap();
    let db = mako_storage_rocksdb::database(dir.path().join("data"), 0, true).unwrap();
    let store = Store::with_engine(0, true, log.clone(), db).unwrap();
    log.start_engine(
        Mode::Local(raft_host::LocalConfig {
            initial_state: [0; 32],
            group: 77,
            directory: dir.path().join("log"),
            create: true,
            sync_writes: true,
        }),
        &store,
        startup::schema(),
        b"rows".to_vec(),
    )
    .unwrap();
    let state = &log.binding.get().unwrap().state;
    let writers = state.writer_epochs(&store);
    // Keep the two parts of a routed attempt alive separately. Switching
    // to historical reads gives up the ability to vote but must not let
    // a concurrent migration run underneath a scan.
    let mut reader = store.log.admit().unwrap();
    let route = store.epochs.enter();
    let earlier = store.protect_recovered().unwrap();
    let route_cut = store.epochs.cut().unwrap();
    let cut = writers.cut().unwrap();
    let later = store.protect_recovered().unwrap();
    reader.historical();
    assert!(!writers.drained(cut).unwrap());
    drop(earlier);
    assert!(writers.drained(cut).unwrap());
    assert!(!store.epochs.drained(route_cut).unwrap());
    assert_eq!(state.gate.lock().active, 1);
    drop(route);
    assert!(store.epochs.drained(route_cut).unwrap());
    drop((later, reader));
    assert_eq!(state.gate.lock().active, 0);
}

/// Only the leader proposes. All replicas install the applied low and flush
/// cold memtables. RocksDB selects and rewrites files in the background.
pub(crate) struct Collector {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

// A group has one timer. All observations that can make a later pass
// skip work (including an idle family flush) belong to one member only.
struct Target {
    store: std::sync::Weak<Store>,
    log: std::sync::Weak<Log<Mode>>,
    drain: Drain,
    installed: MakoTimestamp,
    flushed: MakoTimestamp,
    last: Instant,
}

impl Target {
    fn tick(&mut self, store: &Store, log: &Log<Mode>, flush_interval: Duration) -> Result<()> {
        if let Err(e) = log.advance(store, &mut self.drain) {
            if !matches!(
                e.code,
                ErrorCode::Busy | ErrorCode::RouteChanged | ErrorCode::Unknown
            ) {
                return Err(e);
            }
        }
        let binding = log
            .binding
            .get()
            .ok_or_else(|| storage("log not started"))?;
        let data = &binding.state.persistent;
        let (cutoff, _) = data.history_mark();
        // Both roles follow the same durable mark. Coalesce advances
        // during a slow pass and never queue work.
        if cutoff > self.installed {
            data.refresh_history().map_err(engine)?;
            #[cfg(feature = "adoption-test-hooks")]
            crash_step("refreshed");
            if binding.state.accelerated {
                // Table handles pin their own generation. A replacement
                // starts from the new image's heads, without any old tails.
                for (_, table) in store.tables() {
                    table.tree.collect_history(cutoff).map_err(engine)?;
                }
                #[cfg(feature = "adoption-test-hooks")]
                crash_step("collected");
            }
            self.installed = cutoff;
        }
        // Cold memtables might never fill. Hand those to the native
        // scheduler too, without a periodic whole-database rewrite.
        if cutoff > self.flushed && self.last.elapsed() >= flush_interval {
            data.flush_history().map_err(engine)?;
            self.flushed = cutoff;
            self.last = Instant::now();
        }
        Ok(())
    }
}

impl Collector {
    pub fn start(
        store: &Arc<Store>,
        log: &Arc<Log<Mode>>,
        flush_interval: Duration,
    ) -> Result<Self> {
        Self::start_members([(store, log)], flush_interval)
    }

    pub(crate) fn start_members<'a>(
        members: impl IntoIterator<Item = (&'a Arc<Store>, &'a Arc<Log<Mode>>)>,
        flush_interval: Duration,
    ) -> Result<Self> {
        #[cfg(all(test, feature = "rocksdb-engine"))]
        startup::timer_start("mako-history")?;
        let (stop, receive) = mpsc::channel();
        let mut targets: Vec<_> = members
            .into_iter()
            .map(|(store, log)| Target {
                store: Arc::downgrade(store),
                log: Arc::downgrade(log),
                drain: Drain::default(),
                installed: MakoTimestamp::ZERO,
                flushed: MakoTimestamp::ZERO,
                last: Instant::now(),
            })
            .collect();
        let thread = std::thread::Builder::new()
            .name("mako-history".into())
            .spawn(move || {
                while !targets.is_empty()
                    && matches!(
                        receive.recv_timeout(Duration::from_secs(1)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    )
                {
                    targets.retain_mut(|target| {
                        // No member's admission lock spans another member's
                        // barrier, drain, proposal or native maintenance.
                        if !matches!(receive.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                            return false;
                        }
                        let (Some(store), Some(log)) =
                            (target.store.upgrade(), target.log.upgrade())
                        else {
                            return false;
                        };
                        if let Err(e) = target.tick(&store, &log, flush_interval) {
                            store.fence(e);
                            return false;
                        }
                        true
                    });
                }
            })
            .map_err(storage)?;
        Ok(Self {
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    // Wake idle collectors now. A tick already waiting for a fresh quorum
    // or a proposal needs the log host to shut down before we join it.
    pub(crate) fn request_stop(&mut self) {
        self.stop.take();
    }
}

impl Drop for Collector {
    fn drop(&mut self) {
        self.request_stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
