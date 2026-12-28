//! Leader-only scheduling and admission. Application and replay depend solely
//! on the command, its host position and the previous application image.
use super::*;
use sessions::{now_ms, Command, Kind, Limits, Reservation};

/// One timer per host, including groups. Holding weak references lets a
/// database close even if no transaction has been run since its last open.
pub(super) struct Timer {
    stop: mpsc::Sender<()>,
    thread: Option<JoinHandle<()>>,
}
impl Timer {
    pub(super) fn start<'a>(
        logs: impl IntoIterator<Item = &'a Arc<dyn CommitLog>>,
    ) -> Result<Arc<Self>> {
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
            thread: Some(thread),
        }))
    }
}
impl Drop for Timer {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            if thread.thread().id() != std::thread::current().id() {
                let _ = thread.join();
            }
        }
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
        let permit = self.admit()?;
        let stamp = running.command_stamp(&op, now_ms()?);
        self.propose(
            binding,
            permit.authority().expect("log term"),
            Operation::Session(op),
            stamp,
        )
    }

    fn expire_session(&self, id: u64, time: u64, term: u64) -> Result<bool> {
        let (binding, running) = self.session_binding()?;
        let revision = {
            // Selection and the reservation of a new body take the same lock.
            // Keep the expiry marker through an unknown proposal outcome.
            let index = binding.state.index.lock();
            if !running.begin_expiry(&index.sessions, &index.transactions, id, time, term) {
                return Ok(false);
            }
            index.sessions.live[&id].revision
        };
        let op = Operation::Session(Command::Expire {
            session: id,
            revision,
        });
        if let Err(error) = self.propose(
            binding,
            term,
            op,
            Stamp {
                now_ms: time,
                ..Default::default()
            },
        ) {
            if error.code != ErrorCode::Unknown {
                running.end_expiry(id, term);
            }
            return Err(error);
        }
        Ok(!binding.state.index.lock().sessions.live.contains_key(&id))
    }
}

impl<C: Into<Mode>> Sessions for Log<C> {
    fn check_packet(&self, id: TransactionId, body: bool) -> Result<()> {
        let (binding, running) = self.session_binding()?;
        running.check_packet(&binding.state.index.lock().sessions, id, body)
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
    fn gateway_group(&self, session: u64, number: u64) -> Result<u64> {
        let (binding, _) = self.session_binding()?;
        let permit = self.admit()?;
        self.expire_session(session, now_ms()?, permit.authority().expect("log term"))?;
        let group = {
            let index = binding.state.index.lock();
            index
                .sessions
                .gateway_group(&index.transactions, session, number)?
        };
        permit.check()?;
        Ok(group)
    }
    fn touch(&self, session: u64, number: u64) -> Result<()> {
        let (binding, running) = self.session_binding()?;
        let permit = self.admit()?;
        let term = permit.authority().expect("log term");
        let time = now_ms()?;
        self.expire_session(session, time, term)?;
        let check = || {
            binding
                .state
                .index
                .lock()
                .sessions
                .check_request(session, number)
        };
        check()?;
        let op = Command::Touch { session, number };
        let stamp = running.command_stamp(&op, time);
        self.propose(binding, term, Operation::Session(op), stamp)?;
        // An expiry or prefix advance could have won the race.
        check()
    }
    fn open(&self, kind: Kind) -> Result<u64> {
        let (binding, _) = self.session_binding()?;
        let permit = self.admit()?;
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
        let position = self.propose(
            binding,
            permit.authority().expect("log term"),
            Operation::Session(Command::Open(kind)),
            Stamp {
                now_ms: now_ms()?,
                ..Default::default()
            },
        )?;
        // A lost or rejected open can never return some other caller's ID.
        let id = sessions::issued_id(position)?;
        if binding
            .state
            .index
            .lock()
            .sessions
            .live
            .get(&id)
            .map(|s| s.kind)
            != Some(kind)
        {
            return Err(sessions::busy());
        }
        Ok(id)
    }
    fn reserve(&self, id: TransactionId, ack: u64, kind: Kind, term: u64) -> Result<Reservation> {
        let (binding, running) = self.session_binding()?;
        let status = binding.host.status();
        if !status.is_leader || status.term != term || status.failure.is_some() {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "session authority changed",
            ));
        }
        self.expire_session(id.incarnation, now_ms()?, term)?;
        let index = binding.state.index.lock();
        running.reserve(&index.sessions, &index.transactions, id, ack, kind, term)
    }
    fn respond(
        &self,
        receipt: wire::GatewayReceipt,
        previous_group: u64,
        group: u64,
    ) -> Result<()> {
        let (binding, _) = self.session_binding()?;
        let request = &receipt.request;
        let op = Command::Respond {
            receipt: Box::new(receipt.clone()),
            previous_group,
            group,
        };
        self.control(op)?;
        let index = binding.state.index.lock();
        index
            .sessions
            .check_request(request.client, request.sequence)?;
        if index
            .sessions
            .replies
            .get(&(request.client, request.sequence))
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
        let (binding, _) = self.session_binding()?;
        if limit == 0 || !binding.host.status().is_leader {
            return Ok(0);
        }
        let time = now_ms()?;
        let candidates = {
            let index = binding.state.index.lock();
            index
                .sessions
                .live
                .keys()
                .copied()
                .filter(|id| index.sessions.due(&index.transactions, *id, time, false))
                .collect::<Vec<_>>()
        };
        if candidates.is_empty() {
            return Ok(0);
        }
        let permit = self.admit()?;
        let term = permit.authority().expect("log term");
        let mut expired = 0;
        for id in candidates {
            if expired == limit {
                break;
            }
            expired += usize::from(self.expire_session(id, time, term)?);
        }
        Ok(expired)
    }
}
