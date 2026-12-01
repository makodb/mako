//! Exact alias admission rounds over the original native frame and claim set.
use super::*;
use sto_core::protocol::{
    catalog_view::WriterAdmission,
    read_lease::Origin,
    write_reservations::{Acquisition, Claim, ClaimSet, Id, Mode},
};

#[derive(Clone, Copy)]
enum Change {
    Existing,
    Acquired(Id),
    Promoted(Id),
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum State {
    Pending,
    Confirmed,
    Canceled,
}
pub(super) struct WriterRound {
    attempt: u64,
    mode: Mode,
    native_pending: bool,
    change: Change,
    checked: bool,
    state: State,
}
impl WriterRound {
    pub(super) fn pending(&self) -> bool {
        self.state == State::Pending
    }
}
fn writer_reply(attempt: u64, admission: WriterAdmission) -> Reply {
    Reply::Writer { attempt, admission }
}

impl NativeEngine {
    pub(super) fn catalog_writer(
        &mut self,
        store: &Store,
        descriptor: &Descriptor,
        operation: &Operation,
    ) -> Result<Reply> {
        if let Operation::Mutate {
            access,
            mutation,
            key,
            value,
        } = operation
        {
            return self.catalog_mutation(store, descriptor, access, *mutation, key, value);
        }
        let origin = self.writer_origin();
        let protection = self.protection.as_ref().ok_or_else(invalid)?.clone();
        let slot = self
            .catalog_views
            .slots
            .get_mut(&descriptor.serial())
            .ok_or_else(invalid)?;
        let alias = slot.alias.as_ref().ok_or_else(invalid)?;
        match operation {
            Operation::StageWriter { attempt, mode } => {
                if let Some(prior) = &slot.writer {
                    if *attempt <= prior.attempt || prior.pending() {
                        if *attempt != prior.attempt || *mode != prior.mode {
                            return Err(invalid());
                        }
                        return match prior.state {
                            State::Pending => Ok(writer_reply(*attempt, WriterAdmission::Pending)),
                            State::Confirmed => {
                                Ok(writer_reply(*attempt, WriterAdmission::AlreadyWritable))
                            }
                            State::Canceled => Err(invalid()),
                        };
                    }
                }
                let claim = Claim {
                    scope: descriptor.scope().clone(),
                    mode: *mode,
                };
                let mut desired: Vec<_> = self
                    .writer_claims
                    .iter()
                    .map(|held| held.claim.clone())
                    .collect();
                if let Some(prior) = desired.iter_mut().find(|prior| prior.scope == claim.scope) {
                    if *mode == Mode::Reserved {
                        prior.mode = *mode;
                    }
                } else {
                    desired.push(claim.clone());
                }
                ClaimSet::new(desired)?;
                let mut participant = self.worker.resume_participant().map_err(engine)?;
                let admission = participant
                    .stage_catalog_writer(alias, *attempt)
                    .map_err(engine);
                participant.retain();
                let native_pending = match admission? {
                    sto::CatalogWriterAdmission::Pending => true,
                    sto::CatalogWriterAdmission::AlreadyWritable => false,
                    refusal => {
                        slot.writer = Some(WriterRound {
                            attempt: *attempt,
                            mode: *mode,
                            native_pending: false,
                            change: Change::Existing,
                            checked: false,
                            state: State::Canceled,
                        });
                        return Ok(writer_reply(
                            *attempt,
                            match refusal {
                                sto::CatalogWriterAdmission::SnapshotChanged => {
                                    WriterAdmission::SnapshotChanged
                                }
                                sto::CatalogWriterAdmission::WriterBusy => {
                                    WriterAdmission::WriterBusy
                                }
                                _ => unreachable!("native refusal"),
                            },
                        ));
                    }
                };
                let transition =
                    stage_claim(store, origin, &protection, &mut self.writer_claims, &claim)?;
                let change = match transition {
                    Ok(change) => change,
                    Err(refusal) => {
                        if native_pending {
                            let mut participant =
                                self.worker.resume_participant().map_err(engine)?;
                            let canceled = participant
                                .cancel_catalog_writer(alias, *attempt)
                                .map_err(engine);
                            participant.retain();
                            canceled?;
                        }
                        slot.writer = Some(WriterRound {
                            attempt: *attempt,
                            mode: *mode,
                            native_pending: false,
                            change: Change::Existing,
                            checked: false,
                            state: State::Canceled,
                        });
                        return Ok(writer_reply(*attempt, refusal));
                    }
                };
                let pending = native_pending || !matches!(change, Change::Existing);
                slot.writer = Some(WriterRound {
                    attempt: *attempt,
                    mode: *mode,
                    native_pending,
                    change,
                    checked: !pending,
                    state: if pending {
                        State::Pending
                    } else {
                        State::Confirmed
                    },
                });
                Ok(writer_reply(
                    *attempt,
                    if pending {
                        WriterAdmission::Pending
                    } else {
                        WriterAdmission::AlreadyWritable
                    },
                ))
            }
            Operation::CheckWriter { attempt } => {
                let round = slot.writer.as_mut().ok_or_else(invalid)?;
                if round.attempt != *attempt || round.state == State::Canceled {
                    return Err(invalid());
                }
                // A prior native admission remains valid during a claim-mode
                // promotion. Its original dependencies still validate at 2PC.
                let admission = if !round.native_pending || round.state == State::Confirmed {
                    WriterAdmission::AlreadyWritable
                } else {
                    let facts = slot.view.catalog_facts().map_err(engine)?;
                    if facts.captured != facts.current {
                        WriterAdmission::SnapshotChanged
                    } else if facts.writers != 0 {
                        WriterAdmission::WriterBusy
                    } else {
                        WriterAdmission::Pending
                    }
                };
                round.checked = matches!(
                    admission,
                    WriterAdmission::Pending | WriterAdmission::AlreadyWritable
                );
                Ok(writer_reply(*attempt, admission))
            }
            Operation::ConfirmWriter { attempt } => {
                let round = slot.writer.as_mut().ok_or_else(invalid)?;
                if round.attempt != *attempt || round.state == State::Canceled || !round.checked {
                    return Err(invalid());
                }
                if round.state == State::Pending {
                    if let Change::Promoted(id) = round.change {
                        let held = self
                            .writer_claims
                            .iter_mut()
                            .find(|held| held.id == id)
                            .ok_or_else(invalid)?;
                        store
                            .writer_claims
                            .confirm_promotion(held, origin, &protection)?;
                    }
                    if round.native_pending {
                        let mut participant = self.worker.resume_participant().map_err(engine)?;
                        let confirmed = participant
                            .confirm_catalog_writer(alias, *attempt)
                            .map_err(engine);
                        participant.retain();
                        confirmed?;
                    }
                    round.state = State::Confirmed;
                }
                Ok(Reply::WriterDone { attempt: *attempt })
            }
            Operation::CancelWriter { attempt } => {
                let round = slot.writer.as_mut().ok_or_else(invalid)?;
                if round.attempt != *attempt || round.state == State::Confirmed {
                    return Err(invalid());
                }
                if round.state == State::Pending {
                    if round.native_pending {
                        let mut participant = self.worker.resume_participant().map_err(engine)?;
                        let canceled = participant
                            .cancel_catalog_writer(alias, *attempt)
                            .map_err(engine);
                        participant.retain();
                        canceled?;
                    }
                    undo_claim(
                        store,
                        origin,
                        &protection,
                        &mut self.writer_claims,
                        round.change,
                    )?;
                    round.state = State::Canceled;
                }
                Ok(Reply::WriterDone { attempt: *attempt })
            }
            _ => unreachable!("alias writer control"),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn catalog_mutation(
        &mut self,
        store: &Store,
        descriptor: &Descriptor,
        access: &Access,
        mutation: Mutation,
        key: &[u8],
        value: &[u8],
    ) -> Result<Reply> {
        if self.catalog_views.pending()
            || self.writer_claims.iter().any(|held| held.promotion_pending)
        {
            return Err(invalid());
        }
        let slot = self
            .catalog_views
            .slots
            .get(&descriptor.serial())
            .ok_or_else(invalid)?;
        let alias = slot.alias.as_ref().ok_or_else(invalid)?;
        if !alias.is_writable()
            || !self
                .writer_claims
                .iter()
                .any(|held| held.claim.scope == *descriptor.scope())
        {
            return Err(invalid());
        }
        let protection = self.protection.as_ref().ok_or_else(invalid)?;
        self.reader_claim
            .as_ref()
            .and_then(|readers| readers.find(descriptor.scope()))
            .ok_or_else(invalid)?
            .point(access, key)?;
        protection.point(access, key)?;
        let table = store.table(access.table)?;
        let bytes = self
            .staged_bytes
            .saturating_add(key.len())
            .saturating_add(value.len());
        let limit = if store.journal.durable() {
            sto_core::limits::MAX_TRANSACTION_BYTES
        } else {
            sto_core::protocol::journal::MAX_VOLATILE_PREPARE_BYTES
        };
        if bytes > limit {
            return Err(Error::new(
                ErrorCode::Capacity,
                "cumulative staged values exceed transaction byte limit",
            ));
        }
        self.staged_bytes = bytes;
        self.staged_writes = true;
        let mut participant = self.worker.resume_participant().map_err(engine)?;
        let changed = participant
            .catalog_mutate(
                alias,
                table.log_id,
                match mutation {
                    Mutation::Put => sto::Mutation::Put,
                    Mutation::Insert => sto::Mutation::Insert,
                    Mutation::Remove => sto::Mutation::Remove,
                },
                key,
                value,
                false,
            )
            .map_err(engine);
        participant.retain();
        Ok(Reply::Mutated { changed: changed? })
    }
}

fn stage_claim(
    store: &Store,
    origin: Origin,
    protection: &Protection,
    held: &mut Vec<crate::writer_claims::Held>,
    claim: &Claim,
) -> Result<std::result::Result<Change, WriterAdmission>> {
    let promotion = held
        .iter()
        .position(|prior| prior.claim.scope == claim.scope);
    let result = if let Some(index) = promotion {
        if held[index].promotion_pending {
            return Err(invalid());
        }
        if held[index].claim.mode == Mode::Reserved || claim.mode == Mode::Shared {
            return Ok(Ok(Change::Existing));
        }
        store
            .writer_claims
            .promote(&mut held[index], origin, protection)?
    } else {
        store.writer_claims.acquire(origin, claim, protection)?
    };
    Ok(match result {
        Acquisition::Granted(id) => {
            if promotion.is_some() {
                Ok(Change::Promoted(id))
            } else {
                held.push(crate::writer_claims::Held {
                    id,
                    claim: claim.clone(),
                    promotion_pending: false,
                    exclusion: None,
                    exclusion_source: None,
                    connection_exclusion: None,
                    connection_source: None,
                });
                Ok(Change::Acquired(id))
            }
        }
        Acquisition::Conflict => Err(WriterAdmission::WriterBusy),
        Acquisition::Capacity => Err(WriterAdmission::Capacity),
    })
}
fn undo_claim(
    store: &Store,
    origin: Origin,
    protection: &Protection,
    held: &mut Vec<crate::writer_claims::Held>,
    change: Change,
) -> Result<()> {
    match change {
        Change::Existing => (),
        Change::Promoted(id) => {
            let prior = held
                .iter_mut()
                .find(|prior| prior.id == id)
                .ok_or_else(invalid)?;
            store
                .writer_claims
                .revert_promotion(prior, origin, protection)?;
        }
        Change::Acquired(id) => {
            let index = held
                .iter()
                .position(|prior| prior.id == id)
                .ok_or_else(invalid)?;
            // Native staging proved this alias has no private effects and no
            // overlapping legacy/alias writer. Other catalogs may have writes.
            store.writer_claims.cancel(&held[index], origin, true)?;
            held.remove(index);
        }
    }
    Ok(())
}
