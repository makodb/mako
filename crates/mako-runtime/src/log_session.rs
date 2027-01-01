//! Leader-only scheduling and admission. Application and replay depend solely
//! on the command, its host position and the previous application image.
use super::*;
use sessions::{now_ms, Command, EndSession, Kind, Limits, Reservation, SessionKey, Token};

impl Operation {
    /// Both ways to end a session hold off new bodies until they apply.
    pub(super) fn ends_session(&self) -> Option<u64> {
        match self {
            Self::Session(Command::Expire { session, .. }) => Some(*session),
            Self::Session(Command::Close(session)) => Some(session.id),
            _ => None,
        }
    }
}

/// One timer per host, including groups. Holding weak references lets a
/// database close even if no transaction has been run since its last open.
pub(super) struct Timer {
    stop: mpsc::Sender<()>,
    thread: Mutex<Option<JoinHandle<()>>>,
}
impl Timer {
    pub(super) fn start<'a>(
        logs: impl IntoIterator<Item = &'a Arc<dyn CommitLog>>,
    ) -> Result<Arc<Self>> {
        #[cfg(all(test, feature = "rocksdb-engine"))]
        startup::timer_start("mako-expiry")?;
        let logs: Vec<_> = logs.into_iter().map(Arc::downgrade).collect();
        let (stop, receive) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("mako-expiry".into())
            .spawn(move || {
                // Drain a backlog without sleeping between batches, but revisit
                // shutdown and other members of this host between batches.
                const BATCH: usize = 16;
                let interval = Duration::from_secs(1);
                let mut delay = interval;
                while matches!(
                    receive.recv_timeout(delay),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    delay = interval;
                    for log in logs.iter().filter_map(|weak| weak.upgrade()) {
                        if receive.try_recv().is_ok() {
                            return;
                        }
                        if let Some(sessions) = log.sessions() {
                            // Expiry is opportunistic. Loss of authority or a
                            // quorum will be rechecked before the next attempt.
                            if matches!(sessions.expire_up_to(BATCH), Ok(BATCH)) {
                                delay = Duration::ZERO;
                            }
                        }
                    }
                }
            })
            .map_err(storage)?;
        Ok(Arc::new(Self {
            stop,
            thread: Mutex::new(Some(thread)),
        }))
    }

    pub(super) fn request_stop(&self) {
        let _ = self.stop.send(());
    }

    pub(super) fn join(&self) {
        if let Some(thread) = self.thread.lock().take() {
            if thread.thread().id() != std::thread::current().id() {
                let _ = thread.join();
            }
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.request_stop();
        self.join();
    }
}

/// Session work can lose its authority without leaving locks or rows behind.
/// Only a storage transaction registers in Gate::active.
struct SessionPermit<'a> {
    binding: &'a Binding,
    term: u64,
}
impl CommitPermit for SessionPermit<'_> {
    fn authority(&self) -> Option<u64> {
        Some(self.term)
    }

    fn check(&self) -> Result<()> {
        self.binding.leads(&self.binding.state.gate.lock(), self.term)
    }
}

impl<C: Into<Mode>> Log<C> {
    fn session_binding(&self) -> Result<(&Binding, &sessions::Running)> {
        let binding = self
            .binding
            .get()
            .ok_or_else(|| storage("log not started"))?;
        let running = binding.state.running.as_ref().ok_or_else(|| {
            Error::new(ErrorCode::Invalid, "numbered sessions require one database")
        })?;
        Ok((binding, running))
    }

    fn control(&self, op: Command) -> Result<u64> {
        let (binding, running) = self.session_binding()?;
        let (_, term) = self.authority()?;
        let stamp = running.command_stamp(&op, now_ms()?);
        self.propose(binding, term, Operation::Session(op), stamp)
    }

    fn end_session(&self, id: u64, end: EndSession, term: u64) -> Result<bool> {
        let (binding, running) = self.session_binding()?;
        let (op, stamp) = {
            // Keep the marker through an unknown proposal outcome. Do not
            // hold the index lock while the proposal waits for application.
            let index = binding.state.index.lock();
            let Some(removal) =
                running.begin_expiry(&index.sessions, &index.transactions, id, end, term)?
            else {
                return Ok(false);
            };
            removal
        };
        if let Err(error) = self.propose(binding, term, Operation::Session(op), stamp) {
            if error.code != ErrorCode::Unknown {
                running.end_expiry(id, term);
            }
            return Err(error);
        }
        Ok(!binding.state.index.lock().sessions.live.contains_key(&id))
    }

    /// The Abort of a transaction without rows can be saved after its commit
    /// call timed out. No lane has anything to complete then, so do it here.
    fn finish_orphan(&self, entry: &Entry) -> Result<()> {
        let permit = self.admit_session()?;
        // This record has no transaction holding off the first learner handoff.
        let _handoff = self.admission.read();
        self.apply_admitted(
            &Record::Complete {
                transaction: entry.transaction.clone(),
                outcome: journal::Outcome::Abort,
            },
            &*permit,
            None,
        )
        .map(|_| ())
    }
}

impl<C: Into<Mode>> Sessions for Log<C> {
    fn admit_session(&self) -> Result<Box<dyn CommitPermit + '_>> {
        let (binding, term) = self.authority()?;
        #[cfg(feature = "test-hooks")]
        {
            let after = self.after_session_admission.lock().take();
            if let Some(run) = after {
                run();
            }
        }
        Ok(Box::new(SessionPermit { binding, term }))
    }

    fn retain_participant(&self, id: TransactionId) -> Result<sessions::ParticipantPin> {
        let (binding, running) = self.session_binding()?;
        let index = binding.state.index.lock();
        running.retain_participant(&index.sessions, &index.transactions, id)
    }

    fn check_packet(&self, id: TransactionId, body: bool) -> Result<()> {
        let (binding, running) = self.session_binding()?;
        let index = binding.state.index.lock();
        running.check_packet(&index.sessions, &index.transactions, id, body)
    }
    fn limits(&self) -> Result<Limits> {
        Ok(self
            .session_binding()?
            .0
            .state
            .index
            .lock()
            .sessions
            .header
            .limits)
    }
    fn configure(&self, limits: Limits) -> Result<()> {
        limits.validate()?;
        self.control(Command::Configure(limits))?;
        Ok(())
    }
    fn gateway_group(&self, session: SessionKey, number: u64) -> Result<u64> {
        let (binding, running) = self.session_binding()?;
        let (_, term) = self.authority()?;
        self.end_session(session.id, EndSession::Idle(now_ms()?), term)?;
        let group = {
            let index = binding.state.index.lock();
            let group = index
                .sessions
                .gateway_group(&index.transactions, session, number)?;
            running.check_read_prefix(session.id, number)?;
            group
        };
        binding.leads(&binding.state.gate.lock(), term)?;
        Ok(group)
    }
    fn close(&self, session: SessionKey) -> Result<()> {
        let (_, term) = self.authority()?;
        #[cfg(feature = "test-hooks")]
        {
            let before = self.before_close.lock().take();
            if let Some(run) = before {
                run();
            }
        }
        if self.end_session(session.id, EndSession::Close(session.token), term)? {
            Ok(())
        } else {
            Err(sessions::busy())
        }
    }
    fn never_began(&self, id: TransactionId, seal: bool) -> Result<bool> {
        let (binding, running) = self.session_binding()?;
        let (_, term) = self.authority()?;
        let time = now_ms()?;
        self.end_session(id.incarnation, EndSession::Idle(time), term)?;
        let saved = || {
            let index = binding.state.index.lock();
            index.sessions.check_lookup(id)?;
            running.check_resolution(id)?;
            Ok(index.sessions.sealed(id.incarnation, id.attempt))
        };
        let sealed = saved()?;
        if sealed || !seal {
            return Ok(sealed);
        }
        // Its body could still register. The log would settle that race, but
        // a caller which asks too early must not abort its own transaction.
        if running.is_running(id.incarnation, id.attempt) {
            return Err(sessions::busy());
        }
        let op = Command::Seal {
            session: id.session(),
            number: id.attempt,
        };
        self.propose(binding, term, Operation::Session(op), Stamp::at(time))?;
        saved()
    }
    fn touch(&self, session: SessionKey, number: u64) -> Result<()> {
        let (binding, running) = self.session_binding()?;
        let (_, term) = self.authority()?;
        let time = now_ms()?;
        self.end_session(session.id, EndSession::Idle(time), term)?;
        let check = || {
            binding
                .state
                .index
                .lock()
                .sessions
                .check_request(session, number)?;
            running.check_read_prefix(session.id, number)
        };
        check()?;
        let op = Command::Touch { session, number };
        let stamp = running.command_stamp(&op, time);
        self.propose(binding, term, Operation::Session(op), stamp)?;
        // An expiry or prefix advance could have won the race.
        check()
    }
    fn open(&self, kind: Kind) -> Result<SessionKey> {
        let (binding, _) = self.session_binding()?;
        let (_, term) = self.authority()?;
        let token = sessions::new_token()?;
        let full = || {
            let index = binding.state.index.lock();
            index.sessions.live.len() >= index.sessions.header.limits.max_sessions as usize
        };
        if full() {
            self.expire_up_to(1)?;
            if full() {
                return Err(sessions::busy());
            }
        }
        let position = self
            .propose(
                binding,
                term,
                Operation::Session(Command::Open { kind, token }),
                Stamp::at(now_ms()?),
            )
            .map_err(|mut error| {
                // No number has been issued. If this Open commits, its unused
                // session counts against the usual limit until idle expiry.
                if error.code == ErrorCode::Unknown {
                    error.code = ErrorCode::RouteChanged;
                }
                error
            })?;
        // A lost or rejected open can never return some other caller's ID.
        let id = sessions::issued_id(position)?;
        if binding
            .state
            .index
            .lock()
            .sessions
            .live
            .get(&id)
            .map(|s| (s.kind, s.token))
            != Some((kind, token))
        {
            return Err(sessions::busy());
        }
        Ok(SessionKey { id, token })
    }
    fn reserve_read(
        &self,
        id: Option<TransactionId>,
        ack: u64,
        term: u64,
    ) -> Result<Option<Reservation>> {
        let (binding, running) = self.session_binding()?;
        if binding.host.leader_term() != Some(term) {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "read session authority changed",
            ));
        }
        let index = binding.state.index.lock();
        running.reserve_read(&index.sessions, &index.transactions, id, ack, term)
    }
    fn reserve_body(
        &self,
        id: TransactionId,
        ack: u64,
        kind: Kind,
        term: u64,
    ) -> Result<Reservation> {
        let (binding, running) = self.session_binding()?;
        // A gateway reservation can itself return a saved control reply.
        // A term supplied by the caller does not authorize that read.
        let current = match kind {
            Kind::Gateway => Some(self.authority()?.1),
            Kind::Client => binding.host.leader_term(),
        };
        if current != Some(term) {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "session authority changed",
            ));
        }
        // The first number follows the open directly. A very short idle limit
        // must not end the session in between.
        if id.attempt != 1 {
            self.end_session(id.incarnation, EndSession::Idle(now_ms()?), term)?;
        }
        let index = binding.state.index.lock();
        let pin = running.reserve(&index.sessions, &index.transactions, id, ack, kind, term)?;
        if kind == Kind::Gateway {
            drop(index);
            binding.leads(&binding.state.gate.lock(), term)?;
        }
        Ok(pin)
    }
    fn ensure_sealable(&self, pin: &Reservation) -> Result<()> {
        let (binding, running) = self.session_binding()?;
        let index = binding.state.index.lock();
        if let Some(op) = pin.pending_prefix(&index.sessions)? {
            drop(index);
            let stamp = running.command_stamp(&op, now_ms()?);
            self.propose(binding, pin.term, Operation::Session(op), stamp)?;
            // An applied session command can have lost a race and done
            // nothing. Do not allow a write until it is recoverable.
            if pin
                .pending_prefix(&binding.state.index.lock().sessions)?
                .is_some()
            {
                return Err(sessions::busy());
            }
        }
        Ok(())
    }
    fn respond(
        &self,
        token: Token,
        receipt: wire::GatewayReceipt,
        previous_group: u64,
        group: u64,
    ) -> Result<()> {
        let (binding, _) = self.session_binding()?;
        let request = &receipt.request;
        let op = Command::Respond {
            token,
            receipt: Box::new(receipt.clone()),
            previous_group,
            group,
        };
        self.control(op)?;
        let index = binding.state.index.lock();
        let session = SessionKey {
            id: request.client,
            token,
        };
        index.sessions.check_request(session, request.sequence)?;
        if index
            .sessions
            .replies
            .get(&(request.client, request.sequence))
            .and_then(Option::as_ref)
            != Some(&receipt)
        {
            return Err(Error::new(
                ErrorCode::Unknown,
                "gateway decision raced another registration",
            ));
        }
        Ok(())
    }
    fn expire_up_to(&self, limit: usize) -> Result<usize> {
        let (binding, running) = self.session_binding()?;
        if limit == 0 || !binding.host.status().is_leader {
            return Ok(0);
        }
        let time = now_ms()?;
        let (candidates, orphans) = {
            let index = binding.state.index.lock();
            let (book, entries) = (&index.sessions, &index.transactions);
            let idle = book.live.keys().filter(|id| book.idle(**id, time, false));
            let (due, held): (Vec<u64>, Vec<u64>) =
                idle.partition(|id| book.due(entries, **id, time, false));
            let orphans: Vec<_> = held
                .into_iter()
                .flat_map(|id| book.unresolved(entries, id))
                .filter(|entry| {
                    let id = entry.transaction.id;
                    entry.participant.is_none()
                        && entry.decision == Some(journal::Outcome::Abort)
                        && !running.is_running(id.incarnation, id.attempt)
                })
                .take(limit)
                .cloned()
                .collect();
            (due, orphans)
        };
        for entry in &orphans {
            // The session can expire once it has been idle again. One which
            // cannot be finished yet must not hold up the others.
            let _ = self.finish_orphan(entry);
        }
        if candidates.is_empty() {
            return Ok(0);
        }
        let (_, term) = self.authority()?;
        let mut expired = 0;
        for id in candidates {
            if expired == limit {
                break;
            }
            expired += usize::from(self.end_session(id, EndSession::Idle(time), term)?);
        }
        Ok(expired)
    }
}
