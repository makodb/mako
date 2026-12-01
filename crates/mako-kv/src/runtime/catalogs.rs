use super::*;

impl NativeSession {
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
