use crate::{Error, Result, SqlScope, SqlScopes, WriteMode};
use sto_core::protocol::write_reservations::ClaimSet;

/// Canonical, bounded writer requests for distinct SQL catalogs. A request may
/// cover a subset of the transaction's exact authorized scopes. Admission is one
/// operation; a typed refusal preserves every previously admitted mode.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SqlWriteModes(Vec<(SqlScope, WriteMode)>);

impl SqlWriteModes {
    pub fn new(modes: Vec<(SqlScope, WriteMode)>) -> Result<Self> {
        let claims = ClaimSet::new(
            modes
                .into_iter()
                .map(|(scope, mode)| scope.claim(mode))
                .collect(),
        )
        .map_err(|error| Error::invalid(error.to_string()))?;
        Ok(Self(
            claims
                .into_vec()
                .into_iter()
                .map(|claim| (SqlScope::from_native(claim.scope), claim.mode))
                .collect(),
        ))
    }

    pub fn uniform(scopes: &SqlScopes, mode: WriteMode) -> Self {
        Self(
            scopes
                .as_slice()
                .iter()
                .cloned()
                .map(|scope| (scope, mode))
                .collect(),
        )
    }

    pub fn as_slice(&self) -> &[(SqlScope, WriteMode)] {
        &self.0
    }

    pub fn mode(&self, scope: &SqlScope) -> Option<WriteMode> {
        self.0
            .iter()
            .find(|(held, _)| held == scope)
            .map(|(_, mode)| *mode)
    }

    pub(crate) fn check_scopes(&self, scopes: &SqlScopes) -> Result<()> {
        if self
            .0
            .iter()
            .all(|(scope, _)| scopes.as_slice().contains(scope))
        {
            Ok(())
        } else {
            Err(Error::invalid(
                "writer request exceeds exact SQL catalog scopes",
            ))
        }
    }

    pub(crate) fn with_prior(&self, prior: Option<&Self>) -> Result<Self> {
        let mut modes = prior.map_or_else(Vec::new, |prior| prior.0.clone());
        for (scope, requested) in &self.0 {
            if let Some((_, mode)) = modes.iter_mut().find(|(held, _)| held == scope) {
                if *requested == WriteMode::Reserved {
                    *mode = *requested;
                }
            } else {
                modes.push((scope.clone(), *requested));
            }
        }
        Self::new(modes)
    }

    #[cfg(feature = "rocksdb-engine")]
    pub(crate) fn claims(&self) -> ClaimSet {
        ClaimSet::new(
            self.0
                .iter()
                .map(|(scope, mode)| scope.claim(*mode))
                .collect(),
        )
        .expect("validated SQL write modes")
    }
}

impl From<(SqlScope, WriteMode)> for SqlWriteModes {
    fn from(mode: (SqlScope, WriteMode)) -> Self {
        Self(vec![mode])
    }
}
