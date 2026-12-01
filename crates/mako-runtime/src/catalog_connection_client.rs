//! One independently retained connection for each attached catalog alias.
use super::*;
use sto_core::protocol::reader_exclusion::Admission;

impl Transaction<'_, '_> {
    pub fn export_catalog_connection(
        &mut self,
        alias: &CatalogReadView,
    ) -> Result<Arc<crate::retained_connection::RetainedConnection>> {
        self.attempt(|this| {
            this.check_catalog_view(alias)?;
            this.maintain_read_view()?;
            if let Some(connection) = this.catalog_connections.get(&alias.serial()) {
                return Ok(connection.clone());
            }
            let owners = this.read_view.as_ref().expect("checked alias capture");
            let authority = this
                .store
                .connection_authority(this.protection.as_ref().expect("transaction epoch"))?;
            let remotes = this
                .remotes
                .export_catalog_connections(owners, &alias.descriptor)?;
            let connection = Arc::new(crate::retained_connection::RetainedConnection::new(
                remotes,
                authority,
                this.timeout,
                alias.scope().clone().into(),
            ));
            this.prior_connections.push(connection.clone());
            this.catalog_connections
                .insert(alias.serial(), connection.clone());
            Ok(connection)
        })
    }

    /// Bind one completed membership before admitting this alias's writer.
    /// Other catalogs may already have private effects in the same transaction.
    pub fn bind_catalog_connection_source(
        &mut self,
        alias: &CatalogReadView,
        source: Arc<crate::retained_connection::RetainedConnection>,
    ) -> Result<()> {
        self.attempt(|this| {
            this.check_catalog_view(alias)?;
            this.maintain_read_view()?;
            if let Some((prior, _)) = this.catalog_connection_sources.get(&alias.serial()) {
                return if Arc::ptr_eq(prior, &source) {
                    Ok(())
                } else {
                    Err(Error::new(
                        ErrorCode::Invalid,
                        "alias connection source changed",
                    ))
                };
            }
            if this
                .writer_claims
                .iter()
                .any(|claim| claim.scope == *alias.scope())
            {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "alias connection binding must precede its writer admission",
                ));
            }
            let owners = this.read_view.as_ref().expect("checked alias capture");
            let sources = source.exclusion_sources(&alias.scope().clone().into(), owners)?;
            this.catalog_connection_sources
                .insert(alias.serial(), (source, sources));
            Ok(())
        })
    }

    pub fn exclude_catalog_alias_connections(
        &mut self,
        alias: &CatalogReadView,
    ) -> Result<Admission> {
        let readers = self.exclude_catalog_alias_readers(alias)?;
        if readers != Admission::Granted {
            return Ok(readers);
        }
        self.attempt(|this| {
            let started = Instant::now();
            this.maintain_read_view()?;
            let owners = this
                .read_view
                .as_ref()
                .expect("reader exclusion checked owners");
            let sources = this
                .catalog_connection_sources
                .get(&alias.serial())
                .map(|(_, sources)| sources);
            let admission = this.remotes.exclude_catalog_alias_connections(
                owners,
                &alias.descriptor,
                sources,
            )?;
            if started.elapsed() >= Duration::from_millis(crate::prepared::IDLE_MILLIS / 2) {
                return Err(Error::new(
                    ErrorCode::Transport,
                    "alias connection exclusion exceeded participant lease budget",
                ));
            }
            Ok(admission)
        })
    }
}
