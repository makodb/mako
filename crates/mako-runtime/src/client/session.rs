//! Client-side contiguous acknowledgements. A worker can be reused as soon
//! as cleanup finishes, but its number is never reused, even on a body error.
use super::*;
use parking_lot::Mutex;
use std::{collections::BTreeSet, sync::Weak};
use sto_core::protocol::sessions::{self, Kind, Reservation, SessionKey, Sessions, Token};

#[derive(Default)]
struct Numbers {
    store: Weak<Store>,
    /// Zero until the first transaction.
    session: SessionKey,
    last: u64,
    ack: u64,
    delivered: BTreeSet<u64>,
    // Plain reads which started without a live numbered session.
    unbound: u32,
}

impl Numbers {
    fn reset(&mut self) {
        *self = Self {
            unbound: self.unbound,
            ..Self::default()
        };
    }
}

/// Share between coordinator workers of one logical database connection.
#[derive(Default, Clone)]
pub struct ClientSession(Arc<Mutex<Numbers>>);

impl ClientSession {
    /// A definitive SessionExpired reply lets the next fresh operation
    /// reconnect. A late reply from an earlier session cannot reset its
    /// successor, and saved attempts always keep their original identities.
    pub fn expired(&self, id: journal::TransactionId) {
        let mut state = self.0.lock();
        if state.session == id.session() {
            state.reset();
        }
    }

    /// False for a number of the current session which no transaction took
    /// yet. An ID from an earlier session can only come from a transaction.
    pub fn issued(&self, id: journal::TransactionId) -> bool {
        let state = self.0.lock();
        state.session != id.session() || id.attempt <= state.last
    }

    pub fn is_open(&self) -> bool {
        self.0.lock().session.id != 0
    }

    /// Give up the session and its saved results, so that its place is free at
    /// once. Refused while a transaction runs or its result is not known here:
    /// the results then stay until the session expires.
    pub fn close(&self) -> Result<()> {
        let mut state = self.0.lock();
        if state.unbound > 0 {
            return Err(sessions::busy());
        }
        if state.session.id == 0 {
            return Ok(());
        }
        if state.ack != state.last {
            return Err(sessions::busy());
        }
        if let Some(store) = state.store.upgrade() {
            if let Some(sessions) = store.log.sessions() {
                match sessions.close(state.session) {
                    Err(e) if e.code != ErrorCode::SessionExpired => return Err(e),
                    _ => (),
                }
            }
        }
        *state = Numbers::default();
        Ok(())
    }

    /// Only the receiver of a terminal reply is entitled to seal the number.
    /// Lost replies remain holes, including when higher numbers finish first.
    pub fn acknowledge(&self, id: journal::TransactionId) {
        let mut state = self.0.lock();
        if state.session != id.session() || id.attempt > state.last || id.attempt <= state.ack {
            return;
        }
        state.delivered.insert(id.attempt);
        while let Some(next) = state.ack.checked_add(1) {
            if !state.delivered.remove(&next) {
                break;
            }
            state.ack = next;
        }
    }

    fn take(
        &self,
        sessions: &dyn Sessions,
        store: &Arc<Store>,
        term: u64,
        stream: Stream,
        handoff: bool,
        read: Option<Instant>,
    ) -> Result<Option<Reservation>> {
        // A new transaction has not started, so an expired session is no
        // reason to fail it. Only its successor has to be opened. More than one
        // turn needs an idle limit about as short as a log write.
        const OPENS: usize = 4;
        let mut state = match read {
            Some(end) => self
                .0
                .try_lock_until(end)
                .ok_or_else(|| Error::new(ErrorCode::Transport, "read session deadline elapsed"))?,
            None => self.0.lock(),
        };
        for _ in 0..OPENS {
            if state.unbound > 0
                && (state.last - state.ack).saturating_add(u64::from(state.unbound))
                    >= u64::from(sessions.limits()?.window)
            {
                return Err(sessions::busy());
            }
            if state.session.id == 0 {
                if read.is_none() {
                    state.session = sessions.open(Kind::Client)?;
                    state.store = Arc::downgrade(store);
                }
            } else if !Weak::ptr_eq(&state.store, &Arc::downgrade(store)) {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "session is bound to another database",
                ));
            }
            let id = journal::TransactionId {
                coordinator: stream.node,
                worker: stream.worker,
                incarnation: state.session.id,
                attempt: state.last.checked_add(1).ok_or_else(|| {
                    Error::new(ErrorCode::Capacity, "transaction number exhausted")
                })?,
                token: state.session.token,
            };
            let reservation = if read.is_some() {
                sessions.reserve_read((state.session.id != 0).then_some(id), state.ack, term)
            } else if handoff {
                sessions
                    .reserve(id, state.ack, Kind::Client, term)
                    .map(Some)
            } else {
                sessions
                    .reserve_body(id, state.ack, Kind::Client, term)
                    .map(Some)
            };
            let pin = match reservation {
                Err(e) if e.code == ErrorCode::SessionExpired => {
                    // Saved attempts keep their original identities, and only
                    // asking about one of those reports the expiry.
                    state.reset();
                    continue;
                }
                Ok(None) => {
                    state.unbound += 1;
                    return Ok(None);
                }
                Ok(Some(pin)) => pin,
                Err(error) => return Err(error),
            };
            if pin.saved.is_some() {
                return Err(Error::new(
                    ErrorCode::Unknown,
                    "transaction already registered",
                ));
            }
            state.last = id.attempt;
            return Ok(Some(pin));
        }
        Err(sessions::busy())
    }
}

pub(super) enum Allocation {
    Local(ClientSession),
    Handoff(ClientSession),
    Gateway,
    MultiOwner,
}

pub(super) struct Ticket {
    pin: Option<Reservation>,
    sender: ClientSession,
    handoff: bool,
    plain: bool,
}
impl Ticket {
    pub(super) fn before_write(&self, store: &Store) -> Result<()> {
        let pin = self.pin.as_ref().expect("numbered write");
        if !self.handoff && pin.needs_prefix {
            store
                .log
                .sessions()
                .expect("numbered client")
                .ensure_sealable(pin)?;
        }
        Ok(())
    }

    pub(super) fn finish_read(&self) -> Result<()> {
        self.pin.as_ref().map_or(Ok(()), Reservation::finish_read)
    }

    /// `known` once nothing of this number can still reach the log.
    pub(super) fn finish(self, known: bool, started: bool) {
        let Some(pin) = self.pin else {
            self.sender.0.lock().unbound -= 1;
            return;
        };
        let id = pin.id;
        drop(pin);
        // An embedded point read can never register, even if it lost
        // cleanup. Its participant pin still blocks premature retirement.
        if self.plain || (known && (!self.handoff || !started)) {
            self.sender.acknowledge(id);
        }
    }
}

impl Client {
    /// Workers of a single client may finish in any order.
    pub fn with_session(mut self, session: ClientSession) -> Self {
        self.allocation = Allocation::Local(session);
        self
    }

    /// An outer API which owns delivery calls `ClientSession::acknowledge`
    /// only after receiving the worker's terminal reply.
    pub fn with_handoff(mut self, session: ClientSession) -> Self {
        self.allocation = Allocation::Handoff(session);
        self
    }

    /// Close this client's session after its last transaction. Other clients
    /// may share it; see `ClientSession::close` for when this is refused.
    pub fn close(&mut self) -> Result<()> {
        match &self.allocation {
            Allocation::Local(session) | Allocation::Handoff(session) => session.close(),
            _ => Ok(()),
        }
    }

    pub(crate) fn gateway_number(&mut self, request: &GatewayRequest, token: Token) {
        self.incarnation = request.client;
        self.attempt = request.sequence;
        self.token = token;
        self.allocation = Allocation::Gateway;
    }

    pub(crate) fn multi_owner(&mut self) {
        self.allocation = Allocation::MultiOwner;
    }

    pub(super) fn take_number(
        &mut self,
        store: &Arc<Store>,
        protection: &Protection,
        read: Option<Instant>,
    ) -> Result<Option<Ticket>> {
        if matches!(self.allocation, Allocation::Gateway) {
            // The request dispatcher pins the number through receipt delivery.
            return Ok(None);
        }
        if let (Some(log), Allocation::Local(session) | Allocation::Handoff(session)) =
            (store.log.sessions(), &self.allocation)
        {
            let handoff = matches!(self.allocation, Allocation::Handoff(_));
            let pin = session.take(
                log,
                store,
                protection.authority().unwrap_or(0),
                self.stream,
                handoff,
                read,
            )?;
            if let Some(pin) = &pin {
                self.incarnation = pin.id.incarnation;
                self.attempt = pin.id.attempt;
                self.token = pin.id.token;
            } else {
                // The fresh client's nonce names a single stream lease.
                // Never issue an unlogged session ID.
                self.attempt = 1;
            }
            return Ok(Some(Ticket {
                pin,
                sender: session.clone(),
                handoff,
                plain: read.is_some(),
            }));
        }
        self.attempt = self
            .attempt
            .checked_add(1)
            .ok_or_else(|| Error::new(ErrorCode::Capacity, "transaction attempt exhausted"))?;
        Ok(None)
    }
}
