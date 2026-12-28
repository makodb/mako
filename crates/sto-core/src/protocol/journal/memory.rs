//! Same decisions and lock ordering for the explicitly volatile test log.
use super::*;
use sessions::{now_ms, Command, Kind, Limits, Reservation, Running};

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
        id: Option<TransactionId>,
    ) {
        for removed in &change.remove {
            self.entries.remove(removed);
        }
        self.sessions.publish(change, id);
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

    pub(super) fn expire(&mut self, running: &Running, id: u64, time: u64) -> Result<bool> {
        if !running.begin_expiry(&self.sessions, &self.entries, id, time, 0) {
            return Ok(false);
        }
        let revision = self.sessions.live[&id].revision;
        let result = self.command(
            Command::Expire {
                session: id,
                revision,
            },
            sessions::Stamp::at(time),
        );
        running.end_expiry(id, 0);
        result.map(|_| !self.sessions.live.contains_key(&id))
    }
}

impl Sessions for MemoryLog {
    fn check_packet(&self, id: TransactionId, body: bool) -> Result<()> {
        let running = self
            .running
            .as_ref()
            .ok_or_else(|| invalid("multi-owner log"))?;
        running.check_packet(&self.state.lock().sessions, id, body)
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
    fn open(&self, kind: Kind) -> Result<u64> {
        self.expire_idle()?;
        sessions::issued_id(
            self.state
                .lock()
                .command(Command::Open(kind), sessions::Stamp::at(now_ms()?))?,
        )
    }
    fn gateway_group(&self, session: u64, number: u64) -> Result<u64> {
        self.expire_idle()?;
        let state = self.state.lock();
        state
            .sessions
            .gateway_group(&state.entries, session, number)
    }
    fn touch(&self, session: u64, number: u64) -> Result<()> {
        let running = self
            .running
            .as_ref()
            .ok_or_else(|| invalid("multi-owner log"))?;
        let mut state = self.state.lock();
        let time = now_ms()?;
        state.expire(running, session, time)?;
        let op = Command::Touch { session, number };
        let stamp = running.command_stamp(&op, time);
        state.command(op, stamp)?;
        Ok(())
    }
    fn reserve(&self, id: TransactionId, ack: u64, kind: Kind, term: u64) -> Result<Reservation> {
        let running = self
            .running
            .as_ref()
            .ok_or_else(|| invalid("multi-owner log"))?;
        let mut state = self.state.lock();
        state.expire(running, id.incarnation, now_ms()?)?;
        running.reserve(&state.sessions, &state.entries, id, ack, kind, term)
    }
    fn respond(&self, receipt: GatewayReceipt, previous_group: u64, group: u64) -> Result<()> {
        let running = self
            .running
            .as_ref()
            .ok_or_else(|| invalid("multi-owner log"))?;
        let op = Command::Respond {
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
            count += usize::from(state.expire(running, id, time)?);
        }
        Ok(count)
    }
}
