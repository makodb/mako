//! Catalog views select aliases of the connection's sole transaction owner.
use super::*;
use mako_kv::{AliasCapture, CatalogAdmission, CatalogAlias, SqlScopes};

impl Session {
    pub(super) fn registered_catalogs(&self, state: &State) -> Vec<Self> {
        state
            .catalogs
            .iter()
            .map(|(id, catalog)| {
                let binding = catalog.binding.expect("registered catalog definition");
                Self {
                    database: Database {
                        backend: self.database.backend.clone(),
                        table: binding.table,
                        catalog: binding.catalog,
                        catalog_names: self.database.catalog_names.clone(),
                    },
                    state: self.state.clone(),
                    catalog_id: *id,
                    readonly: self.readonly,
                }
            })
            .collect()
    }

    pub(super) fn successor_aliases(
        state: &State,
        candidate: &StagedSession,
    ) -> mako_kv::Result<Vec<(u64, CatalogAlias)>> {
        state
            .catalogs
            .iter()
            .filter_map(|(id, catalog)| catalog.alias.as_ref().map(|alias| (*id, alias)))
            .map(|(id, alias)| candidate.successor_alias(alias).map(|next| (id, next)))
            .collect()
    }

    pub(super) fn select_catalog(&self, state: &mut State) -> Result<()> {
        let alias = state
            .catalog(self.catalog_id)
            .alias
            .clone()
            .ok_or_else(|| LimboError::InternalError("SQL catalog has no captured alias".into()))?;
        let result = match &mut state.source {
            Source::Active(writer) => writer.select_alias(alias),
            Source::Retained(reader) if reader.session.id() == alias.transaction_id() => {
                reader.alias = alias;
                Ok(())
            }
            _ => Err(Error::new(
                ErrorKind::InvalidArgument,
                "SQL catalog alias lost its original transaction",
            )),
        };
        result.map_err(|error| {
            state.error(&error);
            kv_error(error)
        })
    }

    /// Import all old catalog views into one new attempt. No writer is admitted
    /// here, and previously committed overlays remain read-only inherited data.
    pub(super) fn continue_catalog_reader(&self, state: &mut State) -> Result<()> {
        let Source::Retained(reader) = &mut state.source else {
            unreachable!("retained catalog reader")
        };
        let representative = reader.alias.clone();
        let candidate = reader.session.begin_alias_reader().map_err(|error| {
            state.error(&error);
            kv_error(error)
        })?;
        let alias = match candidate.successor_alias(&representative) {
            Ok(alias) => alias,
            Err(operation) => {
                let id = candidate.id();
                let error = match candidate.rollback() {
                    Ok(()) => operation.with_transaction(id),
                    Err(cleanup) => Error::new(
                        cleanup.kind(),
                        format!(
                        "SQL reader continuation failed: {operation}; cleanup failed: {cleanup}"
                    ),
                    )
                    .with_transaction(id),
                };
                state.error(&error);
                return Err(kv_error(error));
            }
        };
        let mut writer = Writer::with_alias(candidate, alias);
        let prepared = (|| -> mako_kv::Result<_> {
            let aliases = Self::successor_aliases(state, &writer.session)?;
            let marks = state
                .marks
                .iter()
                .map(|_| writer.session.savepoint())
                .collect::<mako_kv::Result<Vec<_>>>()?;
            Ok((aliases, marks))
        })();
        let (aliases, marks) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                return Err(self.cancel_candidate(
                    state,
                    writer,
                    mako_sql_storage::Error::Backend(Failure::Kv(error)),
                ))
            }
        };
        state.source = Source::Active(writer);
        for (id, alias) in aliases {
            state.catalog(id).alias = Some(alias);
        }
        for ((_, token), mark) in state.marks.iter_mut().zip(marks) {
            *token = Some(mark);
        }
        Ok(())
    }

    pub(super) fn capture_added_catalog(&self, state: &mut State) -> Result<()> {
        let scope = SqlScope::new(self.database.table, self.database.catalog.scope_prefix())
            .map_err(kv_error)?;
        let Source::Active(writer) = &mut state.source else {
            unreachable!("new catalog capture has one active owner")
        };
        let result = (|| -> mako_kv::Result<_> {
            let mut scopes = writer
                .session
                .catalog_scopes()
                .expect("SQL owner has catalog scopes")
                .as_slice()
                .to_vec();
            if !scopes.contains(&scope) {
                scopes.push(scope.clone());
                if writer
                    .session
                    .extend_catalog_scopes(SqlScopes::new(scopes)?)?
                    != CatalogAdmission::Admitted
                {
                    return Err(Error::new(
                        ErrorKind::TryAgain,
                        "SQL catalog extension is unavailable",
                    ));
                }
            }
            match writer.session.capture_catalog_alias(scope)? {
                AliasCapture::Ready(alias) => Ok(alias),
                AliasCapture::Blocked | AliasCapture::Capacity => Err(Error::new(
                    ErrorKind::TryAgain,
                    "SQL catalog alias is unavailable",
                )),
            }
        })();
        let id = writer.session.id();
        let alias = result.map_err(|error| {
            let error = error.with_transaction(id);
            state.error(&error);
            kv_error(error)
        })?;
        // A captured view survives even if later metadata validation fails.
        // Retrying can validate that same view, never silently recapture it.
        state.catalog(self.catalog_id).alias = Some(alias);
        Ok(())
    }

    pub(super) fn observe_added_catalog(&self, state: &mut State) -> Result<()> {
        let catalog = state.catalog(self.catalog_id);
        let refresh = !catalog.journal.schema_probe || !catalog.journal.schema_seen;
        let refresh_format = !catalog.journal.schema_probe || !catalog.format.observed;
        let needs_membership = refresh && catalog.journal.membership.is_none();
        let mut format = catalog.format;
        let Source::Active(writer) = &mut state.source else {
            return Err(LimboError::InternalError(
                "new catalog metadata requires an active owner".into(),
            ));
        };
        let result = (|| -> mako_sql_storage::Result<_, Failure> {
            let policy = self.database.catalog.journal_policy(writer)?;
            if refresh_format {
                format.observe(self.database.catalog.page_size(writer)?);
            }
            let membership = if needs_membership && policy == JournalPolicy::Wal {
                Some(Membership {
                    lease: writer
                        .export_connection()
                        .map_err(|e| mako_sql_storage::Error::Backend(Failure::Kv(e)))?,
                    source: writer.session.id(),
                })
            } else {
                None
            };
            Ok((policy, membership))
        })();
        let (policy, membership) = result.map_err(|error| {
            state.storage_error(&error);
            sql_error(error)
        })?;
        let catalog = state.catalog(self.catalog_id);
        catalog.format = format;
        catalog.journal.effective = Some(policy);
        if refresh {
            catalog.refresh_policy(policy);
        }
        if let Some(membership) = membership {
            catalog.journal.membership = Some(membership);
        }
        Ok(())
    }
}

#[cfg(feature = "test-hooks")]
impl Connection {
    /// Provider contract tests use this while the frontend is idle. This does
    /// not perform SQL ATTACH, schema preparation, or attachment membership.
    pub fn catalog_handle_for_test(&self, name: &str) -> Result<Arc<dyn logical::Catalog>> {
        let binding = self
            .session
            .database
            .catalog_names
            .get(name)
            .copied()
            .ok_or_else(|| LimboError::InvalidArgument("unknown configured SQL catalog".into()))?;
        let database = Database {
            backend: self.session.database.backend.clone(),
            table: binding.table,
            catalog: binding.catalog,
            catalog_names: self.session.database.catalog_names.clone(),
        };
        let mut format = FormatState::default();
        format.observe(database.read_page_size().map_err(sql_error)?);
        let mut state = self.session.state.lock().expect("SQL session");
        state.healthy()?;
        let id = state
            .next_catalog
            .checked_add(1)
            .ok_or_else(|| LimboError::InternalError("SQL catalog identities exhausted".into()))?;
        state.next_catalog = id;
        state.catalogs.insert(
            id,
            CatalogState {
                binding: Some(binding),
                format,
                ..CatalogState::default()
            },
        );
        Ok(Arc::new(Session {
            database,
            state: self.session.state.clone(),
            catalog_id: id,
            readonly: self.session.readonly,
        }))
    }

    /// Return the same transaction owner as the idle frontend. Never use both
    /// owners concurrently in a test.
    pub fn logical_owner_for_test(&self) -> Arc<dyn logical::Session> {
        self.session.clone()
    }
}
