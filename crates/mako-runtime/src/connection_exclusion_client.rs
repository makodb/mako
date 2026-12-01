//! Bind completed SQL membership to a fresh captured transaction.
use super::*;
use sto_core::protocol::reader_exclusion::Admission;

impl Transaction<'_, '_> {
    /// Bind the original membership before any candidate data access. The new
    /// transaction has its own certified view; membership is not a snapshot.
    pub fn bind_connection_source(
        &mut self,
        source: Arc<crate::retained_connection::RetainedConnection>,
    ) -> Result<()> {
        self.attempt(|this| {
            if let Some((prior, _)) = &this.connection_source {
                return if Arc::ptr_eq(prior, &source) {
                    Ok(())
                } else {
                    Err(Error::new(ErrorCode::Invalid, "connection source changed"))
                };
            }
            if this.accessed || this.writes || !this.writer_claims.is_empty() {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "connection binding must precede candidate access and writer admission",
                ));
            }
            let scope = this.read_scopes.as_ref().ok_or_else(|| {
                Error::new(
                    ErrorCode::Invalid,
                    "connection binding requires scoped capture",
                )
            })?;
            let owners = this.read_view.as_ref().ok_or_else(|| {
                Error::new(
                    ErrorCode::Invalid,
                    "connection binding requires a certified view",
                )
            })?;
            let sources = source.exclusion_sources(scope, owners)?;
            this.connection_source = Some((source, sources));
            Ok(())
        })
    }

    /// Hold both data-reader and connection exclusion at every original owner.
    /// Pending/Capacity preserves the transaction and every acquired gate.
    pub fn exclude_connections(&mut self) -> Result<Admission> {
        let scope = self.attempt(|this| this.single_writer_scope())?;
        self.exclude_catalog_connections(scope)
    }
    pub fn exclude_catalog_connections(&mut self, scope: sto_core::protocol::write_reservations::Scope) -> Result<Admission> {
        // Acquire the data-reader gates first across the complete participant
        // set. The server also requires its own granted gate before admitting
        // the stronger connection request.
        let readers = self.exclude_catalog_readers(scope.clone())?;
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
            let sources = this.connection_source.as_ref()
                .filter(|(source, _)| source.contains_scope(&scope)).map(|(_, sources)| sources);
            let admission = this.remotes.exclude_connections(owners, &scope, sources)?;
            if started.elapsed() >= Duration::from_millis(crate::prepared::IDLE_MILLIS / 2) {
                return Err(Error::new(
                    ErrorCode::Transport,
                    "connection exclusion reply exceeded the participant lease budget",
                ));
            }
            Ok(admission)
        })
    }
}
