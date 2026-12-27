//! Canonical catalog scopes for one transaction, without admission side effects.
use super::{
    wire::{Error, ErrorCode, Result},
    write_reservations::Scope,
};
use serde::{Deserialize, Serialize};
mod extension;
pub use extension::{Admission, Extension};

/// More than SQLite's maximum 125 attachments plus its main database.
/// TEMP is connection-private and does not need a distributed scope.
pub const MAX_SCOPES: usize = 128;
/// Bound total prefix metadata independently of the transaction's row budget.
/// Every previously valid single scope still fits this budget.
pub const MAX_SCOPE_PREFIX_BYTES: usize = crate::limits::MAX_KEY;

/// Distinct, nonoverlapping prefixes sorted by physical table and prefix.
/// Each entry keeps its own admission identity. Gaps between entries are not
/// authorized, and a wider prefix cannot replace an existing entry implicitly.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Vec<Scope>")]
pub struct ScopeSet(Vec<Scope>);

impl ScopeSet {
    pub fn new(mut scopes: Vec<Scope>) -> Result<Self> {
        if scopes.is_empty() || scopes.len() > MAX_SCOPES {
            return Err(invalid("scope set count is outside 1..=128"));
        }
        let mut prefix_bytes = 0usize;
        for scope in &scopes {
            prefix_bytes = prefix_bytes
                .checked_add(scope.prefix().len())
                .filter(|bytes| *bytes <= MAX_SCOPE_PREFIX_BYTES)
                .ok_or_else(|| invalid("scope set prefix metadata exceeds its byte budget"))?;
        }
        scopes.sort_unstable_by(|left, right| {
            (left.table(), left.prefix()).cmp(&(right.table(), right.prefix()))
        });
        if scopes.windows(2).any(|pair| {
            pair[0].table() == pair[1].table() && pair[1].prefix().starts_with(pair[0].prefix())
        }) {
            return Err(invalid(
                "scope set contains duplicate or overlapping prefixes",
            ));
        }
        Ok(Self(scopes))
    }

    pub fn as_slice(&self) -> &[Scope] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<Scope> {
        self.0
    }

    /// Exact identities, not containment within a wider prefix.
    pub fn contains_scope(&self, scope: &Scope) -> bool {
        self.0
            .binary_search_by(|entry| {
                (entry.table(), entry.prefix()).cmp(&(scope.table(), scope.prefix()))
            })
            .is_ok()
    }

    pub fn contains_set(&self, other: &Self) -> bool {
        other.0.iter().all(|scope| self.contains_scope(scope))
    }

    pub fn contains_key(&self, table: u64, key: &[u8]) -> bool {
        key.len() <= crate::limits::MAX_KEY
            && self
                .0
                .iter()
                .any(|scope| scope.table() == table && key.starts_with(scope.prefix()))
    }

    /// Check the original range before routing splits it. Endpoints belonging
    /// to different catalogs never authorize a scan across the gap.
    pub fn contains_range(
        &self,
        table: u64,
        lower: &super::wire::Bound,
        upper: &super::wire::Bound,
    ) -> bool {
        use super::wire::Bound;
        self.0.iter().any(|scope| {
            if scope.table() != table {
                return false;
            }
            let prefix = scope.prefix();
            let mut end = prefix.to_vec();
            while end.last() == Some(&u8::MAX) {
                end.pop();
            }
            let end = if let Some(last) = end.last_mut() {
                *last += 1;
                Some(end)
            } else {
                None
            };
            let low = match lower {
                Bound::Unbounded => prefix.is_empty(),
                Bound::Included(key) | Bound::Excluded(key) => {
                    key.len() <= crate::limits::MAX_KEY && key.starts_with(prefix)
                }
            };
            let high = match upper {
                Bound::Unbounded => end.is_none(),
                Bound::Included(key) => {
                    key.len() <= crate::limits::MAX_KEY && key.starts_with(prefix)
                }
                Bound::Excluded(key) => {
                    key.len() <= crate::limits::MAX_KEY
                        && (key.starts_with(prefix) || end.as_ref() == Some(key))
                }
            };
            low && high
        })
    }
}

impl From<Scope> for ScopeSet {
    fn from(scope: Scope) -> Self {
        Self(vec![scope])
    }
}

impl TryFrom<Vec<Scope>> for ScopeSet {
    type Error = Error;
    fn try_from(scopes: Vec<Scope>) -> Result<Self> {
        Self::new(scopes)
    }
}

fn invalid(message: &str) -> Error {
    Error::new(ErrorCode::Invalid, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(table: u64, prefix: &[u8]) -> Scope {
        Scope::new(table, prefix.to_vec()).unwrap()
    }

    #[test]
    fn range_authorization_requires_one_complete_catalog_before_routing() {
        use crate::protocol::wire::Bound;
        let scopes = ScopeSet::new(vec![
            scope(1, b"a/"),
            scope(1, b"c/"),
            scope(2, b""),
            scope(1, &[255, 255]),
        ])
        .unwrap();
        assert!(scopes.contains_key(1, b"a/row"));
        assert!(!scopes.contains_key(1, b"b/row"));
        assert!(scopes.contains_key(2, b"b/row"));
        assert!(!scopes.contains_key(3, b"a/row"));
        for (low, high, yes) in [
            (
                Bound::Included(b"a/".to_vec()),
                Bound::Excluded(b"a0".to_vec()),
                true,
            ),
            (
                Bound::Included(b"a/".to_vec()),
                Bound::Excluded(b"c0".to_vec()),
                false,
            ),
            (
                Bound::Included(b"a/".to_vec()),
                Bound::Included(b"a0".to_vec()),
                false,
            ),
            (Bound::Unbounded, Bound::Excluded(b"a0".to_vec()), false),
            (Bound::Included(vec![255, 255]), Bound::Unbounded, true),
        ] {
            assert_eq!(scopes.contains_range(1, &low, &high), yes);
        }
        assert!(scopes.contains_range(2, &Bound::Unbounded, &Bound::Unbounded));
        assert!(!scopes.contains_range(3, &Bound::Unbounded, &Bound::Unbounded));
    }

    #[test]
    fn canonical_order_is_independent_of_attachment_order() {
        let entries = [scope(2, b""), scope(1, b"c/"), scope(1, b"a/")];
        let expected = ScopeSet::new(entries.to_vec()).unwrap();
        for a in 0..3 {
            for b in 0..3 {
                for c in 0..3 {
                    if a != b && b != c && a != c {
                        let set = ScopeSet::new(vec![
                            entries[a].clone(),
                            entries[b].clone(),
                            entries[c].clone(),
                        ])
                        .unwrap();
                        assert_eq!(set, expected);
                        assert_eq!(
                            bincode::serialize(&set).unwrap(),
                            bincode::serialize(&expected).unwrap()
                        );
                    }
                }
            }
        }
        assert_eq!(
            expected.as_slice(),
            &[scope(1, b"a/"), scope(1, b"c/"), scope(2, b"")]
        );
    }

    #[test]
    fn duplicates_overlaps_and_whole_table_aliases_are_rejected_in_either_order() {
        for (a, b) in [
            (b"a".as_slice(), b"a".as_slice()),
            (b"a", b"ab"),
            (b"", b"a"),
            (b"\xff", b"\xff\x00"),
        ] {
            for (left, right) in [(a, b), (b, a)] {
                assert!(ScopeSet::new(vec![scope(1, left), scope(1, right)]).is_err());
                assert!(ScopeSet::new(vec![scope(1, left), scope(2, right)]).is_ok());
            }
        }
        assert!(ScopeSet::new(vec![scope(1, b"a"), scope(1, b"ab"), scope(1, b"z")]).is_err());
    }

    #[test]
    fn collection_count_and_total_prefix_bytes_are_bounded() {
        assert!(ScopeSet::new(vec![]).is_err());
        let entries: Vec<_> = (0..MAX_SCOPES).map(|i| scope(i as u64, b"")).collect();
        assert!(ScopeSet::new(entries.clone()).is_ok());
        let mut too_many = entries;
        too_many.push(scope(MAX_SCOPES as u64, b""));
        assert!(ScopeSet::new(too_many).is_err());
        let maximum = scope(1, &vec![1; MAX_SCOPE_PREFIX_BYTES]);
        assert_eq!(
            ScopeSet::new(vec![maximum.clone()]).unwrap(),
            ScopeSet::from(maximum.clone())
        );
        assert!(ScopeSet::new(vec![maximum, scope(2, b"x")]).is_err());
    }

    #[test]
    fn decoded_sets_receive_the_same_validation() {
        for entries in [
            vec![],
            vec![scope(1, b"x"), scope(1, b"x")],
            vec![scope(1, b""), scope(1, b"x")],
        ] {
            let wire = bincode::serialize(&entries).unwrap();
            assert!(bincode::deserialize::<ScopeSet>(&wire).is_err());
            let wire = serde_json::to_vec(&entries).unwrap();
            assert!(serde_json::from_slice::<ScopeSet>(&wire).is_err());
        }
        let entries = vec![scope(4, b"b"), scope(3, b"a")];
        let canonical = ScopeSet::new(entries.clone()).unwrap();
        let encoded = bincode::serialize(&entries).unwrap();
        assert_eq!(
            bincode::deserialize::<ScopeSet>(&encoded).unwrap(),
            canonical
        );
        assert_eq!(
            serde_json::from_slice::<ScopeSet>(&serde_json::to_vec(&canonical).unwrap()).unwrap(),
            canonical
        );
        let oversized =
            serde_json::json!([{"table":1,"prefix": vec![0u8; crate::limits::MAX_KEY + 1]}]);
        assert!(serde_json::from_value::<ScopeSet>(oversized).is_err());
    }

    #[test]
    fn extension_keeps_exact_prior_claim_identities() {
        let original = ScopeSet::from(scope(1, b"a/"));
        let extended = ScopeSet::new(vec![scope(2, b""), scope(1, b"a/")]).unwrap();
        assert!(extended.contains_set(&original));
        assert!(!original.contains_set(&extended));
        assert!(!ScopeSet::from(scope(1, b"")).contains_set(&original));
        let saved = original.clone();
        let mut duplicate = original.clone().into_vec();
        duplicate.push(scope(1, b"a/"));
        assert!(ScopeSet::new(duplicate).is_err());
        assert_eq!(original, saved);
    }
}
