use super::*;

impl NativeSession {
    pub(super) fn extend_catalog_access(
        &mut self,
        desired: SqlScopes,
    ) -> Result<crate::CatalogAdmission> {
        let TableScope::Sql(prior) = &self.access else {
            return Err(Error::unsupported("catalog extension requires SQL scopes")
                .with_transaction(self.id));
        };
        desired
            .check_extension_of(prior)
            .map_err(|e| e.with_transaction(self.id))?;
        for scope in desired.as_slice() {
            let spec = self
                .shared
                .node
                .schema
                .spec(scope.table())
                .map_err(|e| convert(e).with_transaction(self.id))?;
            if spec.access != TableAccess::Sql {
                return Err(Error::invalid("SQL requires configured SQL-owned tables")
                    .with_transaction(self.id));
            }
        }
        let changed = prior != &desired;
        self.ensure_sql_read_view()?;
        let response = self.call(Command::ExtendCatalogs(desired.native()));
        let response = response.inspect_err(|_| {
            self.invalidate_exports();
        })?;
        let Response::CatalogAdmission(admission) = response else {
            unreachable!()
        };
        if admission == crate::CatalogAdmission::Admitted && changed {
            if let Some(view) = self.exported.take() {
                self.prior_views.push(view);
            }
            if let Some(connection) = self.connection.take() {
                self.prior_connections.push(connection);
            }
            self.access = TableScope::Sql(desired);
        }
        Ok(admission)
    }

    pub(super) fn single_sql_scope(&self) -> Result<SqlScope> {
        let TableScope::Sql(scopes) = &self.access else {
            return Err(Error::unsupported("catalog exclusion requires SQL scopes")
                .with_transaction(self.id));
        };
        scopes
            .single()
            .cloned()
            .map_err(|e| e.with_transaction(self.id))
    }

    pub(super) fn admit_catalog_modes(&mut self, modes: SqlWriteModes) -> Result<WriteAdmission> {
        let TableScope::Sql(scopes) = &self.access else {
            return Err(
                Error::unsupported("catalog writer admission requires SQL scopes")
                    .with_transaction(self.id),
            );
        };
        modes
            .check_scopes(scopes)
            .map_err(|e| e.with_transaction(self.id))?;
        let desired = modes
            .with_prior(self.admitted.as_ref())
            .map_err(|e| e.with_transaction(self.id))?;
        self.ensure_sql_read_view()?;
        // Let the native transaction check health even for already held modes.
        let Response::Admission(admission) = self.call(Command::AdmitCatalogs(modes.claims()))?
        else {
            unreachable!()
        };
        if admission == WriteAdmission::Admitted {
            self.admitted = Some(desired);
        }
        Ok(admission)
    }

    pub(super) fn exclude_catalog(
        &mut self,
        scope: SqlScope,
        connections: bool,
    ) -> Result<crate::ReaderExclusion> {
        if self.admitted.as_ref().and_then(|modes| modes.mode(&scope)) != Some(WriteMode::Reserved)
        {
            return Err(
                Error::invalid("catalog exclusion requires its Reserved writer")
                    .with_transaction(self.id),
            );
        }
        let scope = scope.claim(WriteMode::Reserved).scope;
        let command = if connections {
            Command::ExcludeConnections(scope)
        } else {
            Command::ExcludeReaders(scope)
        };
        match self.call(command)? {
            Response::Exclusion(admission) => Ok(admission),
            _ => unreachable!(),
        }
    }
}
