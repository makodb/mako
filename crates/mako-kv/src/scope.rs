use crate::{Bound, Error, ErrorKind, Result, WriteAdmission};

/// An immutable SQL storage scope in one physical table. The prefix is opaque
/// to Mako KV; an empty prefix covers the entire table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SqlScope(sto_core::protocol::write_reservations::Scope);

impl SqlScope {
    pub fn new(table: u64, prefix: Vec<u8>) -> Result<Self> {
        sto_core::protocol::write_reservations::Scope::new(table, prefix)
            .map(Self)
            .map_err(|error| Error::invalid(error.to_string()))
    }
    pub fn table(&self) -> u64 {
        self.0.table()
    }
    pub fn prefix(&self) -> &[u8] {
        self.0.prefix()
    }
    pub(crate) fn check_point(&self, table: u64, key: &[u8]) -> Result<()> {
        if table != self.table() || !self.contains(key) {
            return Err(Error::invalid("key is outside this SQL storage scope"));
        }
        Ok(())
    }
    pub(crate) fn check_range(&self, table: u64, lower: &Bound, upper: &Bound) -> Result<()> {
        if table != self.table() || !self.contains_range(lower, upper) {
            return Err(Error::invalid("range is outside this SQL storage scope"));
        }
        Ok(())
    }
    fn contains_range(&self, lower: &Bound, upper: &Bound) -> bool {
        let lower_valid = match lower {
            Bound::Unbounded => self.prefix().is_empty(),
            Bound::Included(key) | Bound::Excluded(key) => self.contains(key),
        };
        let upper_valid = match upper {
            Bound::Unbounded => self.end().is_none(),
            Bound::Included(key) => self.contains(key),
            Bound::Excluded(key) => self.contains(key) || self.end().as_ref() == Some(key),
        };
        lower_valid && upper_valid
    }
    fn contains(&self, key: &[u8]) -> bool {
        key.len() <= sto_core::limits::MAX_KEY && key.starts_with(self.prefix())
    }
    fn end(&self) -> Option<Vec<u8>> {
        let mut end = self.prefix().to_vec();
        while end.last() == Some(&u8::MAX) {
            end.pop();
        }
        *end.last_mut()? += 1;
        Some(end)
    }
    pub(crate) fn from_native(scope: sto_core::protocol::write_reservations::Scope) -> Self {
        Self(scope)
    }
    pub(crate) fn claim(
        &self,
        mode: crate::WriteMode,
    ) -> sto_core::protocol::write_reservations::Claim {
        sto_core::protocol::write_reservations::Claim {
            scope: self.0.clone(),
            mode,
        }
    }
}

/// Immutable catalog ownership for one shared SQL transaction. Construction
/// rejects duplicates and overlapping prefixes instead of widening access.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SqlScopes(Vec<SqlScope>);

impl SqlScopes {
    pub fn new(scopes: Vec<SqlScope>) -> Result<Self> {
        sto_core::protocol::scope_set::ScopeSet::new(
            scopes.into_iter().map(|scope| scope.0).collect(),
        )
        .map(|set| Self(set.into_vec().into_iter().map(SqlScope).collect()))
        .map_err(|error| Error::invalid(error.to_string()))
    }

    pub fn as_slice(&self) -> &[SqlScope] {
        &self.0
    }

    pub(crate) fn scope_for_point(&self, table: u64, key: &[u8]) -> Result<&SqlScope> {
        self.0.iter().find(|scope| scope.table() == table && scope.contains(key))
            .ok_or_else(|| Error::invalid("key is outside these SQL storage scopes"))
    }

    pub(crate) fn single(&self) -> Result<&SqlScope> {
        match self.as_slice() {
            [scope] => Ok(scope),
            _ => Err(Error::invalid("operation requires an explicit SQL catalog scope")),
        }
    }

    pub(crate) fn check_extension_of(&self, prior: &Self) -> Result<()> {
        if self == prior { return Ok(()); }
        sto_core::protocol::scope_set::Extension::new(prior.native(), self.native())
            .map(|_| ())
            .map_err(|error| Error::invalid(error.to_string()))
    }

    pub(crate) fn native(&self) -> sto_core::protocol::scope_set::ScopeSet {
        sto_core::protocol::scope_set::ScopeSet::new(
            self.0.iter().map(|scope| scope.0.clone()).collect(),
        ).expect("validated SQL scopes")
    }

    pub(crate) fn check_point(&self, table: u64, key: &[u8]) -> Result<()> {
        self.0
            .iter()
            .find(|scope| scope.table() == table && scope.contains(key))
            .ok_or_else(|| Error::invalid("key is outside these SQL storage scopes"))?
            .check_point(table, key)
    }

    pub(crate) fn check_range(&self, table: u64, lower: &Bound, upper: &Bound) -> Result<()> {
        self.0
            .iter()
            .find(|scope| scope.table() == table && scope.contains_range(lower, upper))
            .ok_or_else(|| Error::invalid("range must lie within one SQL storage scope"))?
            .check_range(table, lower, upper)
    }
}

impl From<SqlScope> for SqlScopes {
    fn from(scope: SqlScope) -> Self {
        Self(vec![scope])
    }
}

pub(crate) fn admission_result(admission: WriteAdmission) -> Result<()> {
    match admission {
        WriteAdmission::Admitted => Ok(()),
        WriteAdmission::SnapshotChanged => {
            Err(Error::new(ErrorKind::Busy, "retained view is stale"))
        }
        WriteAdmission::WriterBusy => Err(Error::new(
            ErrorKind::TryAgain,
            "another writer holds the SQL scope",
        )),
        WriteAdmission::Capacity => Err(Error::new(
            ErrorKind::TryAgain,
            "writer admission capacity is occupied",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_catalog_scopes_never_coalesce_into_one_scan() {
        let set = SqlScopes::new(vec![
            SqlScope::new(1, vec![0]).unwrap(),
            SqlScope::new(1, vec![1]).unwrap(),
            SqlScope::new(2, vec![255]).unwrap(),
            SqlScope::new(3, vec![]).unwrap(),
        ])
        .unwrap();
        assert!(set
            .check_range(1, &Bound::Included(vec![0]), &Bound::Excluded(vec![2]))
            .is_err());
        assert!(set
            .check_range(1, &Bound::Included(vec![0]), &Bound::Excluded(vec![1]))
            .is_ok());
        assert!(set
            .check_range(1, &Bound::Included(vec![1]), &Bound::Excluded(vec![2]))
            .is_ok());
        assert!(set
            .check_range(2, &Bound::Included(vec![255]), &Bound::Unbounded)
            .is_ok());
        assert!(set
            .check_range(3, &Bound::Unbounded, &Bound::Unbounded)
            .is_ok());
        assert!(set
            .check_range(4, &Bound::Unbounded, &Bound::Unbounded)
            .is_err());
        assert!(set
            .check_point(1, &vec![0; sto_core::limits::MAX_KEY + 1])
            .is_err());
    }

    #[test]
    fn finite_prefix_end_is_exclusive_and_carries_over_trailing_ff() {
        let scope = SqlScope::new(7, vec![1, 255]).unwrap();
        assert_eq!(scope.end(), Some(vec![2]));
        let lower = Bound::Included(vec![1, 255]);
        assert!(scope
            .check_range(7, &lower, &Bound::Excluded(vec![2]))
            .is_ok());
        assert!(scope
            .check_range(7, &lower, &Bound::Included(vec![2]))
            .is_err());
        assert!(scope.check_range(7, &lower, &Bound::Unbounded).is_err());
        assert!(scope
            .check_range(7, &Bound::Unbounded, &Bound::Excluded(vec![2]))
            .is_err());
        assert!(scope
            .check_range(8, &lower, &Bound::Excluded(vec![2]))
            .is_err());
        assert!(scope.check_point(7, &[1, 255, 0]).is_ok());
        assert!(scope.check_point(7, &[1]).is_err());
        assert!(scope.check_point(8, &[1, 255]).is_err());
    }

    #[test]
    fn empty_and_all_ff_prefixes_have_no_finite_upper_bound() {
        for prefix in [vec![], vec![255], vec![255, 255]] {
            let scope = SqlScope::new(1, prefix.clone()).unwrap();
            assert_eq!(scope.end(), None);
            assert!(scope
                .check_range(1, &Bound::Included(prefix.clone()), &Bound::Unbounded)
                .is_ok());
            assert_eq!(
                scope
                    .check_range(1, &Bound::Unbounded, &Bound::Unbounded)
                    .is_ok(),
                prefix.is_empty()
            );
        }
    }

    #[test]
    fn maximum_prefix_and_key_lengths_apply_to_points_and_range_bounds() {
        let max = sto_core::limits::MAX_KEY;
        let prefix = vec![1; max];
        let scope = SqlScope::new(1, prefix.clone()).unwrap();
        let oversized = vec![1; max + 1];
        assert!(SqlScope::new(1, oversized.clone()).is_err());
        assert!(scope.check_point(1, &prefix).is_ok());
        assert!(scope.check_point(1, &oversized).is_err());
        assert!(scope
            .check_range(
                1,
                &Bound::Included(prefix.clone()),
                &Bound::Included(prefix)
            )
            .is_ok());
        assert!(scope
            .check_range(
                1,
                &Bound::Included(oversized.clone()),
                &Bound::Included(oversized)
            )
            .is_err());
    }

    #[test]
    fn every_accepted_bounded_interval_contains_only_owned_keys() {
        let alphabet = [0, 1, 254, 255];
        let mut keys = vec![vec![]];
        for a in alphabet {
            keys.push(vec![a]);
            for b in alphabet {
                keys.push(vec![a, b]);
            }
        }
        let mut bounds = vec![Bound::Unbounded];
        for key in &keys {
            bounds.push(Bound::Included(key.clone()));
            bounds.push(Bound::Excluded(key.clone()));
        }
        for prefix in &keys {
            let scope = SqlScope::new(1, prefix.clone()).unwrap();
            let end = scope.end().map_or(Bound::Unbounded, Bound::Excluded);
            assert!(scope
                .check_range(1, &Bound::Included(prefix.clone()), &end)
                .is_ok());
            for lower in &bounds {
                for upper in &bounds {
                    if scope.check_range(1, lower, upper).is_err() {
                        continue;
                    }
                    for key in &keys {
                        let after = match lower {
                            Bound::Unbounded => true,
                            Bound::Included(v) => key >= v,
                            Bound::Excluded(v) => key > v,
                        };
                        let before = match upper {
                            Bound::Unbounded => true,
                            Bound::Included(v) => key <= v,
                            Bound::Excluded(v) => key < v,
                        };
                        if after && before {
                            assert!(key.starts_with(prefix));
                        }
                    }
                }
            }
        }
    }
}
