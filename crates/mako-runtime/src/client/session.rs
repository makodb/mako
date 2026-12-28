//! Client-side contiguous acknowledgements. A worker can be reused as soon
//! as cleanup finishes, but its number is never reused, even on a body error.
use super::*;
use parking_lot::Mutex;
use std::{collections::BTreeSet, sync::Weak};
use sto_core::protocol::sessions::{Kind, Reservation, Sessions};

#[derive(Default)]
struct Numbers {
    store: Weak<Store>,
    id: u64,
    last: u64,
    ack: u64,
    delivered: BTreeSet<u64>,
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
        if state.id == id.incarnation {
            *state = Numbers::default();
        }
    }

    /// Only the receiver of a terminal reply is entitled to seal the number.
    /// Lost replies remain holes, including when higher numbers finish first.
    pub fn acknowledge(&self, id: journal::TransactionId) {
        let mut state = self.0.lock();
        if state.id != id.incarnation || id.attempt > state.last || id.attempt <= state.ack {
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
    ) -> Result<(journal::TransactionId, Reservation)> {
        let mut state = self.0.lock();
        if state.id == 0 {
            state.id = sessions.open(Kind::Client)?;
            state.store = Arc::downgrade(store);
        } else if !Weak::ptr_eq(&state.store, &Arc::downgrade(store)) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "session is bound to another database",
            ));
        }
        let id = journal::TransactionId {
            coordinator: stream.node,
            worker: stream.worker,
            incarnation: state.id,
            attempt: state
                .last
                .checked_add(1)
                .ok_or_else(|| Error::new(ErrorCode::Capacity, "transaction number exhausted"))?,
        };
        let pin = sessions
            .reserve(id, state.ack, Kind::Client, term)
            .inspect_err(|e| {
                if e.code == ErrorCode::SessionExpired {
                    // Return the error to this caller. A subsequent fresh request
                    // can connect again, and resolution still uses the original ID.
                    *state = Numbers::default();
                }
            })?;
        if pin.saved.is_some() {
            return Err(Error::new(
                ErrorCode::Unknown,
                "transaction already registered",
            ));
        }
        state.last = id.attempt;
        Ok((id, pin))
    }
}

pub(super) enum Allocation {
    Local(ClientSession),
    Handoff(ClientSession),
    Gateway,
    MultiOwner,
}

pub(super) struct Ticket {
    pin: Reservation,
    id: journal::TransactionId,
    sender: ClientSession,
    handoff: bool,
}
impl Ticket {
    pub(super) fn finish(self, known: bool, started: bool) {
        drop(self.pin);
        if known && (!self.handoff || !started) {
            self.sender.acknowledge(self.id);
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

    pub(crate) fn gateway_number(&mut self, request: &GatewayRequest) {
        self.incarnation = request.client;
        self.attempt = request.sequence;
        self.allocation = Allocation::Gateway;
    }

    pub(crate) fn multi_owner(&mut self) {
        self.allocation = Allocation::MultiOwner;
    }

    pub(super) fn take_number(
        &mut self,
        store: &Arc<Store>,
        protection: &Protection,
    ) -> Result<Option<Ticket>> {
        if matches!(self.allocation, Allocation::Gateway) {
            // The request dispatcher pins the number through receipt delivery.
            return Ok(None);
        }
        if let (Some(log), Allocation::Local(session) | Allocation::Handoff(session)) =
            (store.log.sessions(), &self.allocation)
        {
            let (id, pin) =
                session.take(log, store, protection.authority().unwrap_or(0), self.stream)?;
            self.incarnation = id.incarnation;
            self.attempt = id.attempt;
            return Ok(Some(Ticket {
                pin,
                id,
                sender: session.clone(),
                handoff: matches!(self.allocation, Allocation::Handoff(_)),
            }));
        }
        self.attempt = self
            .attempt
            .checked_add(1)
            .ok_or_else(|| Error::new(ErrorCode::Capacity, "transaction attempt exhausted"))?;
        Ok(None)
    }
}
