//! Per-catalog modes, with one undo boundary across all original participants.
use super::*;
use sto_core::protocol::write_reservations::{
    Acquisition, Admission, Claim, ClaimSet, Id, Mode, Scope,
};

impl Transaction<'_, '_> {
    /// Preserve the single-catalog entry point through the same admission path.
    pub fn admit_scoped_write(&mut self, claim: Claim) -> Result<Admission> {
        self.admit_catalog_writes(claim.into())
    }

    /// Acquire new catalog claims and provisionally promote existing Shared
    /// claims. Confirm promotions only after the entire operation can succeed.
    /// A typed refusal retracts only this call's changes and preserves all prior
    /// modes, reads and private effects. Errors fence the original transaction.
    pub fn admit_catalog_writes(&mut self, requested: ClaimSet) -> Result<Admission> {
        self.attempt(|this| {
            let started = Instant::now();
            this.maintain_read_view()?;
            let result = this.admit_catalog_writes_inner(requested)?;
            if started.elapsed() >= Duration::from_millis(crate::prepared::IDLE_MILLIS / 2) {
                return Err(Error::new(
                    ErrorCode::Transport,
                    "writer admission reply exceeded the participant lease budget",
                ));
            }
            Ok(result)
        })
    }

    fn admit_catalog_writes_inner(&mut self, requested: ClaimSet) -> Result<Admission> {
        if self.read_scopes.as_ref().is_some_and(|scopes| {
            requested
                .as_slice()
                .iter()
                .any(|claim| !scopes.contains_scope(&claim.scope))
        }) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "writer request exceeds captured SQL catalog scopes",
            ));
        }
        let owners = self.read_view.clone().ok_or_else(|| {
            Error::new(
                ErrorCode::Invalid,
                "scoped writer requires a captured read view",
            )
        })?;
        if owners != self.remotes.owners() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "writer admission owner set changed",
            ));
        }
        let mut desired = self.writer_claims.clone();
        let mut changes = Vec::new();
        for claim in requested.as_slice() {
            if let Some(prior) = desired.iter_mut().find(|prior| prior.scope == claim.scope) {
                if prior.mode == Mode::Shared && claim.mode == Mode::Reserved {
                    *prior = claim.clone();
                    changes.push((claim.clone(), true));
                }
            } else {
                desired.push(claim.clone());
                changes.push((claim.clone(), false));
            }
        }
        // Validate the union, not only the new request: separate calls cannot
        // bypass overlap, count or aggregate prefix limits.
        let desired = ClaimSet::new(desired)?;
        if changes.is_empty() {
            return Ok(Admission::Admitted);
        }
        if (self.writer_admitted && self.writer_claims.is_empty())
            || (self.writes && changes.iter().any(|(_, promotion)| !promotion))
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "new scoped claims must precede native writes and unscoped writer admission",
            ));
        }
        // First write admission certifies the fixed view. Later reservations
        // retain that admission fact; actual dependencies still validate at 2PC.
        let first = !self.writer_admitted;
        if first {
            let admission = self.remotes.read_view_admission(&owners)?;
            if admission != Admission::Admitted {
                return Ok(admission);
            }
        }
        let mut acquired = Vec::new();
        let mut promoted = Vec::new();
        for (claim, promotion) in &changes {
            for &owner in &owners {
                let action = if *promotion {
                    Action::PromoteWriter {
                        owner,
                        claim: claim.clone(),
                    }
                } else {
                    Action::AcquireWriter {
                        owner,
                        claim: claim.clone(),
                    }
                };
                let Value::WriterClaim(result) = self.remotes.call(owner, action)? else {
                    return Err(Error::new(
                        ErrorCode::Transport,
                        "missing catalog writer admission result",
                    ));
                };
                match result {
                    Acquisition::Granted(id) => {
                        if id.owner != owner || id.incarnation == 0 || id.serial == 0 {
                            return Err(Error::new(
                                ErrorCode::Transport,
                                "invalid catalog writer identity",
                            ));
                        }
                        if *promotion {
                            promoted.push(id);
                        } else {
                            acquired.push(id);
                        }
                    }
                    Acquisition::Conflict | Acquisition::Capacity => {
                        self.undo_writer_changes(&acquired, &promoted)?;
                        return Ok(if result == Acquisition::Conflict {
                            Admission::WriterBusy
                        } else {
                            Admission::Capacity
                        });
                    }
                }
            }
        }
        if first {
            let admission = self.remotes.read_view_admission(&owners)?;
            if admission != Admission::Admitted {
                self.undo_writer_changes(&acquired, &promoted)?;
                return Ok(admission);
            }
        }
        // There can be no typed refusal after the first confirmation. Any lost
        // response here requires original-ID cleanup, keeping every claim held.
        for &id in &promoted {
            if self
                .remotes
                .call(id.owner, Action::ConfirmWriterPromotion { id })?
                != Value::Done
            {
                return Err(Error::new(
                    ErrorCode::Transport,
                    "missing catalog promotion confirmation",
                ));
            }
        }
        self.writer_claims = desired.into_vec();
        self.writer_admitted = true;
        Ok(Admission::Admitted)
    }

    fn undo_writer_changes(&mut self, acquired: &[Id], promoted: &[Id]) -> Result<()> {
        let reverted = self.revert_writer_promotions(promoted);
        let cancelled = self.retract_writer_claims(acquired);
        reverted.and(cancelled)
    }

    pub(super) fn single_writer_scope(&self) -> Result<Scope> {
        let [claim] = self.writer_claims.as_slice() else {
            return Err(Error::new(
                ErrorCode::Invalid,
                "operation requires one writer scope; select a catalog explicitly",
            ));
        };
        Ok(claim.scope.clone())
    }
}
