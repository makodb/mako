//! Extend exact authorization while preserving the original physical snapshots.
use super::*;
use sto_core::protocol::scope_set::{Admission, Extension, ScopeSet};

impl Transaction<'_, '_> {
    /// Add catalogs to the same attempt and captured base. This does not capture
    /// later per-database snapshots. A typed refusal preserves the old scopes,
    /// writer modes, private effects and exports. Errors fence this identity.
    pub fn extend_catalog_scopes(&mut self, desired: ScopeSet) -> Result<Admission> {
        self.attempt(|this| {
            let started = Instant::now();
            this.maintain_read_view()?;
            let expected = this.read_scopes.clone().ok_or_else(|| {
                Error::new(
                    ErrorCode::Invalid,
                    "catalog extension requires scoped capture",
                )
            })?;
            if expected == desired {
                return Ok(Admission::Admitted);
            }
            let extension = Extension::new(expected, desired.clone())?;
            if this.writes {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "catalog extension must precede native mutations",
                ));
            }
            let owners = this
                .read_view
                .clone()
                .expect("scoped capture has original owners");
            if owners != this.remotes.owners() {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "catalog extension owner set changed",
                ));
            }
            let mut prepared = Vec::new();
            for &owner in &owners {
                let Value::CatalogExtension(admission) = this.remotes.call(
                    owner,
                    Action::PrepareCatalogExtension {
                        owner,
                        extension: extension.clone(),
                    },
                )?
                else {
                    return Err(Error::new(
                        ErrorCode::Transport,
                        "missing catalog extension admission",
                    ));
                };
                if admission != Admission::Admitted {
                    this.cancel_catalog_extensions(&prepared, &extension)?;
                    return this.extension_deadline(started, admission);
                }
                prepared.push(owner);
            }
            // Once any owner confirms, uncertainty requires original-ID cleanup.
            // There are no healthy refusals after this point.
            for &owner in &owners {
                if this.remotes.call(
                    owner,
                    Action::ConfirmCatalogExtension {
                        owner,
                        extension: extension.clone(),
                    },
                )? != Value::Done
                {
                    return Err(Error::new(
                        ErrorCode::Transport,
                        "missing catalog extension confirmation",
                    ));
                }
            }
            if let Some(view) = this.exported_read_view.take() {
                this.prior_read_views.push(view);
            }
            if let Some(connection) = this.exported_connection.take() {
                this.prior_connections.push(connection);
            }
            this.read_scopes = Some(desired);
            this.extension_deadline(started, Admission::Admitted)
        })
    }

    fn extension_deadline(&self, started: Instant, admission: Admission) -> Result<Admission> {
        if started.elapsed() >= Duration::from_millis(crate::prepared::IDLE_MILLIS / 2) {
            Err(Error::new(
                ErrorCode::Transport,
                "catalog extension exceeded its participant lease budget",
            ))
        } else {
            Ok(admission)
        }
    }

    fn cancel_catalog_extensions(&mut self, owners: &[u32], extension: &Extension) -> Result<()> {
        let mut failure = None;
        for &owner in owners {
            let result = self.remotes.call(
                owner,
                Action::CancelCatalogExtension {
                    owner,
                    extension: extension.clone(),
                },
            );
            match result {
                Ok(Value::Done) => (),
                Ok(_) => {
                    failure.get_or_insert_with(|| {
                        Error::new(
                            ErrorCode::Transport,
                            "missing catalog extension cancellation",
                        )
                    });
                }
                Err(error) => {
                    failure.get_or_insert(error);
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }
}
