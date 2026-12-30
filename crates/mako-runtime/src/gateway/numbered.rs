//! The journal owns the receipt of each mutation and group command, including
//! across a leader change. Reads borrow a number only for admission.
use super::*;
use sto_core::protocol::journal::{Outcome, TransactionId};

impl State {
    pub(super) fn numbered(
        &self,
        sessions: &dyn sessions::Sessions,
        worker: &mut sto::Worker,
        lane: u32,
        request: GatewayRequest,
        delivery: (sessions::Token, u64),
    ) -> Result<GatewayResponse> {
        // A retry waits for the first execution, then looks up the mutation's
        // result or takes another read. Never cache a reply here.
        // Group changes share a turn per session. Zero is never a storage
        // sequence. Independent numbered storage operations remain concurrent.
        let turn = match request.kind {
            core::BEGIN | core::COMMIT | core::ROLLBACK => 0,
            _ => request.sequence,
        };
        let key = (request.client, turn);
        let join = self.joins.lock().entry(key).or_default().clone();
        let result = {
            let _turn = join.lock();
            self.run_numbered(sessions, worker, lane, request, delivery)
        };
        let mut joins = self.joins.lock();
        drop(join);
        if Arc::strong_count(&joins[&key]) == 1 {
            joins.remove(&key);
        }
        result
    }

    fn run_numbered(
        &self,
        sessions: &dyn sessions::Sessions,
        worker: &mut sto::Worker,
        lane: u32,
        request: GatewayRequest,
        (token, acknowledged): (sessions::Token, u64),
    ) -> Result<GatewayResponse> {
        let id = TransactionId {
            coordinator: self.store.owner,
            worker: 0x8000_0000 + lane,
            incarnation: request.client,
            attempt: request.sequence,
            token,
        };
        let service =
            crate::receiver::ParticipantService::for_store(&self.store, self.network.clone())?;
        service.recover()?;
        let permit = sessions.admit_session()?;
        // Rejection here says nothing about other deliveries of this number.
        // Once reserved, a loss of the session can leave a write unresolved.
        let read = request.kind == core::GET;
        let ticket = sessions.reserve(
            id,
            acknowledged,
            sessions::Kind::Gateway,
            permit.authority().unwrap_or(0),
        )?;
        self.run_reserved(sessions, worker, lane, request, &*permit, &ticket)
            .map_err(|error| match error.code {
                ErrorCode::SessionExpired if !read => Error::new(ErrorCode::Unknown, error.message),
                _ => error,
            })
    }

    fn run_reserved(
        &self,
        sessions: &dyn sessions::Sessions,
        worker: &mut sto::Worker,
        lane: u32,
        request: GatewayRequest,
        permit: &dyn sto_core::protocol::contracts::CommitPermit,
        ticket: &sessions::Reservation,
    ) -> Result<GatewayResponse> {
        let id = ticket.id;
        let read = request.kind == core::GET;
        if (read && (ticket.reply.is_some() || ticket.saved.is_some()))
            || (!read && ticket.was_read)
        {
            return Ok(response(&request, rejected()));
        }
        if let Some(reply) = &ticket.reply {
            return Ok(if reply.matches(&request) {
                sessions.touch(id.session(), id.attempt)?;
                reply.response.clone()
            } else {
                response(&request, rejected())
            });
        }
        if let Some(saved) = ticket.saved {
            sessions.touch(id.session(), id.attempt)?;
            if let Some(reply) = self.finish_run(saved, &request)? {
                return Ok(response(&request, reply));
            }
        }
        let intent = crate::gateway_client::intent(&request)?;
        let group = (ticket.live.group != 0).then_some(ticket.live.group);
        let (admission, group) = core::Gateway::numbered(intent, group);
        let reply = match admission {
            core::Admission::Reply(reply) => reply,
            core::Admission::Execute => {
                let valid = request.target.as_ref().is_some_and(|target| {
                    target.owner == self.store.owner
                        && self.schema.log_id(target.access.table).ok() == Some(target.log_id)
                });
                if !valid {
                    rejected()
                } else {
                    let reply = match self.local(worker, lane, &request, Some(id.token)) {
                        Ok(reply) => reply,
                        Err(error) if read => return Err(error),
                        Err(error)
                            if matches!(
                                error.code,
                                ErrorCode::SessionBusy
                                    | ErrorCode::OldNumber
                                    | ErrorCode::SessionExpired
                            ) =>
                        {
                            return Err(error)
                        }
                        Err(error) => failed(error, false),
                    };
                    if !read
                        && matches!(
                            reply.outcome,
                            core::COMMITTED | core::UNKNOWN | core::IN_FLIGHT
                        )
                    {
                        return Ok(response(&request, reply));
                    }
                    // This is the final answer. It takes the place of the last
                    // aborted run, if that one was registered at all.
                    reply
                }
            }
        };
        let result = response(&request, reply);
        permit.check()?;
        if read {
            ticket.finish_read()?;
            return Ok(result);
        }
        sessions.respond(
            id.token,
            GatewayReceipt {
                request,
                response: result.clone(),
            },
            ticket.live.group,
            group.unwrap_or(0),
        )?;
        Ok(result)
    }

    /// What an earlier run of this request left. None means that it aborted,
    /// or never registered, and holds nothing any more.
    pub(super) fn finish_run(
        &self,
        id: TransactionId,
        request: &GatewayRequest,
    ) -> Result<Option<core::Reply>> {
        let saved = match self.store.journal.lookup(id) {
            // This run ended before its Begin. The number still shows the
            // aborted run of another lane, which was dealt with before.
            Err(error) if error.code == ErrorCode::Conflict => return Ok(None),
            saved => saved?,
        };
        let Some(saved) = saved else {
            return Ok(None);
        };
        let participant = saved.participant.as_ref();
        if participant
            .and_then(|p| p.receipt.as_ref())
            .is_some_and(|receipt| !receipt.matches(request))
        {
            return Ok(Some(rejected()));
        }
        // Either completion can have applied without the participant getting
        // its reply. Finish on the original lane before returning a Commit or
        // allowing another run to replace an Abort.
        let outcome = crate::client::resolve_transaction(
            self.network.clone(),
            self.store.clone(),
            id,
            Duration::from_secs(5),
        )?;
        if outcome == Outcome::Abort {
            return Ok(None);
        }
        let saved = self
            .store
            .gateway_receipt(request, Some(id.session()))?
            .ok_or_else(|| Error::new(ErrorCode::Unknown, "missing gateway receipt"))?;
        Ok(Some(terminal(
            saved.status,
            saved.outcome,
            saved.op_result,
            saved.value,
        )))
    }
}
