//! Each outstanding gateway number owns its receipt. The authoritative
//! journal is also the reply cache, including across a leader change.
use super::*;
use sto_core::protocol::journal::{Outcome, TransactionId};

impl State {
    pub(super) fn numbered(
        &self,
        sessions: &dyn sessions::Sessions,
        worker: &mut sto::Worker,
        lane: u32,
        request: GatewayRequest,
        acknowledged: u64,
    ) -> Result<GatewayResponse> {
        // A retry reaching another worker waits for the first execution,
        // then reads its authoritative result. Never cache a reply here.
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
            self.run_numbered(sessions, worker, lane, request, acknowledged)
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
        acknowledged: u64,
    ) -> Result<GatewayResponse> {
        let id = TransactionId {
            coordinator: self.store.owner,
            worker: 0x8000_0000 + lane,
            incarnation: request.client,
            attempt: request.sequence,
        };
        let service =
            crate::receiver::ParticipantService::for_store(&self.store, self.network.clone())?;
        service.recover()?;
        let permit = self.store.log.admit()?;
        let ticket = sessions.reserve(
            id,
            acknowledged,
            sessions::Kind::Gateway,
            permit.authority().unwrap_or(0),
        )?;
        if let Some(reply) = &ticket.reply {
            return Ok(if reply.matches(&request) {
                sessions.touch(id.incarnation, id.attempt)?;
                reply.response.clone()
            } else {
                response(&request, rejected())
            });
        }
        if let Some(saved) = ticket.saved {
            sessions.touch(saved.incarnation, saved.attempt)?;
            return self.replay(saved, &request);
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
                    let reply = match self.local(worker, lane, &request, true) {
                        Ok(reply) => reply,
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
                    if matches!(
                        reply.outcome,
                        core::COMMITTED | core::UNKNOWN | core::IN_FLIGHT
                    ) {
                        return Ok(response(&request, reply));
                    }
                    // A registered abort has its own saved terminal result.
                    // Pre-registration failures use the control reply below.
                    if self.store.journal.lookup(id)?.is_some() {
                        return self.replay(id, &request);
                    }
                    reply
                }
            }
        };
        let result = response(&request, reply);
        permit.check()?;
        sessions.respond(
            GatewayReceipt {
                request,
                response: result.clone(),
            },
            ticket.live.group,
            group.unwrap_or(0),
        )?;
        Ok(result)
    }

    fn replay(&self, id: TransactionId, request: &GatewayRequest) -> Result<GatewayResponse> {
        let saved =
            self.store.journal.lookup(id)?.ok_or_else(|| {
                Error::new(ErrorCode::Unknown, "gateway registration unavailable")
            })?;
        if saved
            .participant
            .as_ref()
            .and_then(|p| p.receipt.as_ref())
            .is_some_and(|receipt| !receipt.matches(request))
        {
            return Ok(response(request, rejected()));
        }
        let outcome = match saved.participant.as_ref().and_then(|p| p.outcome) {
            Some(outcome) => outcome,
            None => crate::client::resolve_transaction(
                self.network.clone(),
                self.store.clone(),
                id,
                Duration::from_secs(5),
            )?,
        };
        match outcome {
            Outcome::Commit => self
                .store
                .gateway_receipt(request)?
                .ok_or_else(|| Error::new(ErrorCode::Unknown, "missing gateway receipt")),
            Outcome::Abort => Ok(response(
                request,
                terminal(4, core::ABORTED, false, Vec::new()),
            )),
        }
    }
}
