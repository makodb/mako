//! Same decisions and lock ordering for the explicitly volatile test log.
use super::*;
use sessions::{now_ms, Command, EndSession, Kind, Limits, Reservation, Running, SessionKey, Token};

impl Volatile {
    pub(super) fn next(&self) -> Result<u64> {
        self.position
            .checked_add(1)
            .ok_or_else(|| invalid("volatile log exhausted"))
    }

    pub(super) fn publish(
        &mut self,
        position: u64,
        change: sessions::Change,
        entry: Option<&Entry>,
    ) {
        for removed in &change.remove {
            self.entries.remove(removed);
        }
        self.sessions.publish(change, entry);
        self.position = position;
    }

    fn command(&mut self, op: Command, stamp: sessions::Stamp) -> Result<u64> {
        let position = self.next()?;
        let change = self
            .sessions
            .command(&self.entries, &op, stamp, position, position)?;
        self.publish(position, change, None);
        Ok(position)
    }

    pub(super) fn expire(&mut self, running: &Running, id: u64, end: EndSession) -> Result<bool> {
        let Some((op, stamp)) = running.begin_expiry(&self.sessions, &self.entries, id, end, 0)?
        else {
            return Ok(false);
        };
        let result = self.command(op, stamp);
        if !self.sessions.live.contains_key(&id) {
            running.removed(id);
        }
        running.end_expiry(id, 0);
        result.map(|_| !self.sessions.live.contains_key(&id))
    }
}

impl Sessions for MemoryLog {
    fn admit_session(&self) -> Result<Box<dyn crate::protocol::contracts::CommitPermit + '_>> {
        Ok(Box::new(()))
    }

    fn retain_participant(&self, id: TransactionId) -> Result<sessions::ParticipantPin> {
        let running = self
            .running
            .as_ref()
            .ok_or_else(|| invalid("multi-owner log"))?;
        let state = self.state.lock();
        running.retain_participant(&state.sessions, &state.entries, id)
    }

    fn check_packet(&self, id: TransactionId, body: bool) -> Result<()> {
        let running = self
            .running
            .as_ref()
            .ok_or_else(|| invalid("multi-owner log"))?;
        let state = self.state.lock();
        running.check_packet(&state.sessions, &state.entries, id, body)
    }
    fn limits(&self) -> Result<Limits> {
        Ok(self.state.lock().sessions.header.limits)
    }
    fn configure(&self, limits: Limits) -> Result<()> {
        self.state
            .lock()
            .command(Command::Configure(limits), sessions::Stamp::at(now_ms()?))?;
        Ok(())
    }
    fn open(&self, kind: Kind) -> Result<SessionKey> {
        self.expire_idle()?;
        let token = sessions::new_token()?;
        let stamp = sessions::Stamp::at(now_ms()?);
        let position = self
            .state
            .lock()
            .command(Command::Open { kind, token }, stamp)?;
        Ok(SessionKey {
            id: sessions::issued_id(position)?,
            token,
        })
    }
    fn close(&self, session: SessionKey) -> Result<()> {
        let running = self
            .running
            .as_ref()
            .ok_or_else(|| invalid("multi-owner log"))?;
        let mut state = self.state.lock();
        if state.expire(running, session.id, EndSession::Close(session.token))? {
            Ok(())
        } else {
            Err(sessions::busy())
        }
    }
    fn never_began(&self, id: TransactionId, seal: bool) -> Result<bool> {
        let running = self
            .running
            .as_ref()
            .ok_or_else(|| invalid("multi-owner log"))?;
        let mut state = self.state.lock();
        let time = now_ms()?;
        state.expire(running, id.incarnation, EndSession::Idle(time))?;
        state.sessions.check_lookup(id)?;
        running.check_resolution(id)?;
        if seal && !state.sessions.sealed(id.incarnation, id.attempt) {
            if running.is_running(id.incarnation, id.attempt) {
                return Err(sessions::busy());
            }
            let op = Command::Seal {
                session: id.session(),
                number: id.attempt,
            };
            state.command(op, sessions::Stamp::at(time))?;
        }
        Ok(state.sessions.sealed(id.incarnation, id.attempt))
    }
    fn gateway_group(&self, session: SessionKey, number: u64) -> Result<u64> {
        self.expire_idle()?;
        let state = self.state.lock();
        let group = state
            .sessions
            .gateway_group(&state.entries, session, number)?;
        if let Some(running) = &self.running {
            running.check_read_prefix(session.id, number)?;
        }
        Ok(group)
    }
    fn touch(&self, session: SessionKey, number: u64) -> Result<()> {
        let running = self
            .running
            .as_ref()
            .ok_or_else(|| invalid("multi-owner log"))?;
        let mut state = self.state.lock();
        let time = now_ms()?;
        state.expire(running, session.id, EndSession::Idle(time))?;
        state.sessions.check_request(session, number)?;
        running.check_read_prefix(session.id, number)?;
        let op = Command::Touch { session, number };
        let stamp = running.command_stamp(&op, time);
        state.command(op, stamp)?;
        Ok(())
    }
    fn reserve_read(
        &self,
        id: Option<TransactionId>,
        ack: u64,
        term: u64,
    ) -> Result<Option<Reservation>> {
        let running = self
            .running
            .as_ref()
            .ok_or_else(|| invalid("multi-owner log"))?;
        let state = self.state.lock();
        running.reserve_read(&state.sessions, &state.entries, id, ack, term)
    }
    fn reserve_body(
        &self,
        id: TransactionId,
        ack: u64,
        kind: Kind,
        term: u64,
    ) -> Result<Reservation> {
        let running = self
            .running
            .as_ref()
            .ok_or_else(|| invalid("multi-owner log"))?;
        let mut state = self.state.lock();
        if id.attempt != 1 {
            state.expire(running, id.incarnation, EndSession::Idle(now_ms()?))?;
        }
        running.reserve(&state.sessions, &state.entries, id, ack, kind, term)
    }
    fn ensure_sealable(&self, pin: &Reservation) -> Result<()> {
        let running = self
            .running
            .as_ref()
            .ok_or_else(|| invalid("multi-owner log"))?;
        let mut state = self.state.lock();
        if let Some(op) = pin.pending_prefix(&state.sessions)? {
            let stamp = running.command_stamp(&op, now_ms()?);
            state.command(op, stamp)?;
        }
        Ok(())
    }
    fn respond(
        &self,
        token: Token,
        receipt: GatewayReceipt,
        previous_group: u64,
        group: u64,
    ) -> Result<()> {
        let running = self
            .running
            .as_ref()
            .ok_or_else(|| invalid("multi-owner log"))?;
        let op = Command::Respond {
            token,
            receipt: Box::new(receipt),
            previous_group,
            group,
        };
        let stamp = running.command_stamp(&op, now_ms()?);
        self.state.lock().command(op, stamp)?;
        Ok(())
    }
    fn expire_up_to(&self, limit: usize) -> Result<usize> {
        let running = self
            .running
            .as_ref()
            .ok_or_else(|| invalid("multi-owner log"))?;
        let mut state = self.state.lock();
        let time = now_ms()?;
        let ids: Vec<_> = state.sessions.live.keys().copied().collect();
        let mut count = 0;
        for id in ids {
            if count == limit {
                break;
            }
            count += usize::from(state.expire(running, id, EndSession::Idle(time))?);
        }
        Ok(count)
    }
}
