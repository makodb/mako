//! Bounded, canonical per-catalog writer modes for one admission operation.
use super::{Claim, Error, Result, Scope};
use crate::protocol::scope_set::ScopeSet;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Vec<Claim>")]
pub struct ClaimSet(Vec<Claim>);

impl ClaimSet {
    pub fn new(mut claims: Vec<Claim>) -> Result<Self> {
        ScopeSet::new(claims.iter().map(|claim| claim.scope.clone()).collect())?;
        claims.sort_unstable_by(|left, right| {
            (left.scope.table(), left.scope.prefix())
                .cmp(&(right.scope.table(), right.scope.prefix()))
        });
        Ok(Self(claims))
    }
    pub fn as_slice(&self) -> &[Claim] {
        &self.0
    }
    pub fn into_vec(self) -> Vec<Claim> {
        self.0
    }
    pub fn get(&self, scope: &Scope) -> Option<&Claim> {
        self.0
            .binary_search_by(|claim| {
                (claim.scope.table(), claim.scope.prefix()).cmp(&(scope.table(), scope.prefix()))
            })
            .ok()
            .map(|index| &self.0[index])
    }
}
impl From<Claim> for ClaimSet {
    fn from(claim: Claim) -> Self {
        Self(vec![claim])
    }
}
impl TryFrom<Vec<Claim>> for ClaimSet {
    type Error = Error;
    fn try_from(claims: Vec<Claim>) -> Result<Self> {
        Self::new(claims)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{
        scope_set::{MAX_SCOPES, MAX_SCOPE_PREFIX_BYTES},
        write_reservations::Mode,
    };
    fn claim(table: u64, prefix: &[u8], mode: Mode) -> Claim {
        Claim {
            scope: Scope::new(table, prefix.to_vec()).unwrap(),
            mode,
        }
    }
    #[test]
    fn canonical_order_preserves_each_catalog_mode() {
        let a = claim(1, b"a/", Mode::Reserved);
        let z = claim(1, b"z/", Mode::Shared);
        let table = claim(2, b"", Mode::Reserved);
        let set = ClaimSet::new(vec![table.clone(), z.clone(), a.clone()]).unwrap();
        assert_eq!(set.as_slice(), &[a.clone(), z.clone(), table.clone()]);
        for claim in [a, z, table] {
            assert_eq!(set.get(&claim.scope), Some(&claim));
        }
        assert!(set
            .get(&Scope::new(1, b"middle/".to_vec()).unwrap())
            .is_none());
    }
    #[test]
    fn conflicting_modes_and_overlapping_scopes_are_not_coalesced() {
        assert!(ClaimSet::new(vec![]).is_err());
        assert!(ClaimSet::new(vec![
            claim(1, b"a/", Mode::Shared),
            claim(1, b"a/", Mode::Reserved)
        ])
        .is_err());
        assert!(ClaimSet::new(vec![
            claim(1, b"a/", Mode::Shared),
            claim(1, b"a/child", Mode::Reserved)
        ])
        .is_err());
    }
    #[test]
    fn collection_count_and_metadata_budget_apply_before_admission() {
        let maximum: Vec<_> = (0..MAX_SCOPES)
            .map(|table| claim(table as u64, b"", Mode::Shared))
            .collect();
        assert!(ClaimSet::new(maximum.clone()).is_ok());
        let mut over = maximum;
        over.push(claim(MAX_SCOPES as u64, b"", Mode::Shared));
        assert!(ClaimSet::new(over).is_err());
        assert!(ClaimSet::new(vec![
            claim(1, &vec![0; MAX_SCOPE_PREFIX_BYTES], Mode::Shared),
            claim(2, b"x", Mode::Reserved)
        ])
        .is_err());
    }
    #[test]
    fn decoded_sets_validate_scopes_and_never_weaken_unknown_modes() {
        let entries = vec![
            claim(2, b"z/", Mode::Reserved),
            claim(1, b"a/", Mode::Shared),
        ];
        let set = ClaimSet::new(entries.clone()).unwrap();
        assert_eq!(
            bincode::deserialize::<ClaimSet>(&bincode::serialize(&entries).unwrap()).unwrap(),
            set
        );
        assert_eq!(
            serde_json::from_slice::<ClaimSet>(&serde_json::to_vec(&set).unwrap()).unwrap(),
            set
        );
        for json in [
            serde_json::json!([]),
            serde_json::json!([{"scope":{"table":1,"prefix":[]},"mode":2}]),
            serde_json::json!([{"scope":{"table":1,"prefix":[]},"mode":0},{"scope":{"table":1,"prefix":[1]},"mode":1}]),
        ] {
            assert!(serde_json::from_value::<ClaimSet>(json).is_err());
        }
    }
}
