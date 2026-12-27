//! All-owner alias writer admission, with exact rollback of tentative changes.
use super::*;
use sto_core::protocol::{
    catalog_view::{Operation, Reply, WriterAdmission},
    verified::read_view::Round,
    write_reservations::{Admission, Claim, ClaimSet, Mode},
};

impl Transaction<'_, '_> {
    /// Certify this alias's own immutable base while preserving earlier aliases
    /// and private writes. A typed refusal leaves the original transaction live.
    /// An uncertain response requires cleanup of that original transaction ID.
    pub fn admit_catalog_writer(
        &mut self,
        view: &CatalogReadView,
        mode: Mode,
    ) -> Result<Admission> {
        self.attempt(|this| {
            let started = Instant::now();
            this.check_catalog_view(view)?;
            this.maintain_read_view()?;
            let owners = this.read_view.clone().ok_or_else(bad_reply)?;
            if owners != this.remotes.owners() {
                return Err(bad_reply());
            }
            let mut desired = this.writer_claims.clone();
            if let Some(prior) = desired
                .iter_mut()
                .find(|prior| prior.scope == *view.scope())
            {
                if mode == Mode::Reserved {
                    prior.mode = mode;
                }
            } else {
                desired.push(Claim {
                    scope: view.scope().clone(),
                    mode,
                });
            }
            let desired = ClaimSet::new(desired)?;
            this.catalog_writer_serial = this
                .catalog_writer_serial
                .checked_add(1)
                .filter(|serial| *serial <= sto_core::catalog::adoption::MAX_ATTEMPT)
                .ok_or_else(|| {
                    Error::new(ErrorCode::Capacity, "catalog writer attempts exhausted")
                })?;
            let attempt = this.catalog_writer_serial;
            let mut round = Round::new(owners.len()).ok_or_else(bad_reply)?;
            let mut pending = Vec::new();
            let mut refusal = None;
            for (member, &owner) in owners.iter().enumerate() {
                match this.alias_writer_reply(
                    owner,
                    view,
                    attempt,
                    Operation::StageWriter { attempt, mode },
                )? {
                    WriterAdmission::Pending => pending.push(owner),
                    WriterAdmission::AlreadyWritable => (),
                    admission => {
                        refusal = Some(admission);
                        break;
                    }
                }
                if !round.record_capture(member) {
                    return Err(bad_reply());
                }
            }
            if refusal.is_none() {
                if !round.begin_validation() {
                    return Err(bad_reply());
                }
                for (member, &owner) in owners.iter().enumerate() {
                    // No-op owners retain a prior complete distributed admission.
                    let admission = if pending.contains(&owner) {
                        this.alias_writer_reply(
                            owner,
                            view,
                            attempt,
                            Operation::CheckWriter { attempt },
                        )?
                    } else {
                        WriterAdmission::AlreadyWritable
                    };
                    let current = matches!(
                        admission,
                        WriterAdmission::Pending | WriterAdmission::AlreadyWritable
                    );
                    if !round.record_check(member, current) {
                        refusal = Some(admission);
                        break;
                    }
                }
            }
            if let Some(refusal) = refusal {
                // Every pending owner is attempted even after a lost cancellation.
                let mut failure = None;
                for owner in pending {
                    match this.catalog_view_call(
                        owner,
                        &view.descriptor,
                        Operation::CancelWriter { attempt },
                    ) {
                        Ok(Reply::WriterDone { attempt: actual }) if actual == attempt => (),
                        Ok(_) => {
                            failure.get_or_insert_with(bad_reply);
                        }
                        Err(error) => {
                            failure.get_or_insert(error);
                        }
                    }
                }
                if let Some(error) = failure {
                    return Err(error);
                }
                deadline(started)?;
                return Ok(match refusal {
                    WriterAdmission::SnapshotChanged => Admission::SnapshotChanged,
                    WriterAdmission::WriterBusy => Admission::WriterBusy,
                    WriterAdmission::Capacity => Admission::Capacity,
                    _ => return Err(bad_reply()),
                });
            }
            if !round.ready() {
                return Err(bad_reply());
            }
            // There is no recoverable refusal after the first confirmation.
            for owner in pending {
                if this.catalog_view_call(
                    owner,
                    &view.descriptor,
                    Operation::ConfirmWriter { attempt },
                )? != (Reply::WriterDone { attempt })
                {
                    return Err(bad_reply());
                }
            }
            deadline(started)?;
            this.writer_claims = desired.into_vec();
            this.writer_admitted = true;
            Ok(Admission::Admitted)
        })
    }

    fn alias_writer_reply(
        &mut self,
        owner: u32,
        view: &CatalogReadView,
        attempt: u64,
        operation: Operation,
    ) -> Result<WriterAdmission> {
        match self.catalog_view_call(owner, &view.descriptor, operation)? {
            Reply::Writer {
                attempt: actual,
                admission,
            } if actual == attempt => Ok(admission),
            _ => Err(bad_reply()),
        }
    }

    /// Mutate an explicitly admitted alias through its original participant.
    /// Its private values remain separate from sibling aliases of the same scope.
    pub fn mutate_catalog_view(
        &mut self,
        view: &CatalogReadView,
        target: &Target,
        mutation: Mutation,
        key: &[u8],
        value: &[u8],
    ) -> Result<bool> {
        self.attempt(|this| {
            this.check_catalog_view(view)?;
            this.access_owner(target.owner)?;
            if key.len() > MAX_KEY || value.len() > MAX_VALUE {
                return Err(Error::new(
                    ErrorCode::Capacity,
                    "catalog mutation exceeds protocol limits",
                ));
            }
            this.remotes.bind_target(target, key)?;
            match this.catalog_view_call(
                target.owner,
                &view.descriptor,
                Operation::Mutate {
                    access: target.access.clone(),
                    mutation,
                    key: key.to_vec(),
                    value: value.to_vec(),
                },
            )? {
                Reply::Mutated { changed } => {
                    this.writes = true;
                    Ok(changed)
                }
                _ => Err(bad_reply()),
            }
        })
    }

    pub fn mutate_catalog_view_routed(
        &mut self,
        view: &CatalogReadView,
        schema: &crate::migration::Schema,
        table: TableKey,
        mutation: Mutation,
        key: &[u8],
        value: &[u8],
    ) -> Result<bool> {
        self.attempt(|this| {
            this.check_catalog_view(view)?;
            let target = this.routed_target(schema, table, key)?;
            this.mutate_catalog_view(view, &target, mutation, key, value)
        })
    }
}
fn bad_reply() -> Error {
    Error::new(
        ErrorCode::Transport,
        "missing or mismatched catalog writer reply",
    )
}
fn deadline(started: Instant) -> Result<()> {
    if started.elapsed() >= Duration::from_millis(crate::prepared::IDLE_MILLIS / 2) {
        Err(Error::new(
            ErrorCode::Transport,
            "catalog writer admission exceeded its participant lease budget",
        ))
    } else {
        Ok(())
    }
}
