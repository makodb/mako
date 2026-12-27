//! An additive authorization transition, separate from physical snapshot capture.
use super::*;

/// Both sets retain their exact bounded scope identities. A strict extension
/// cannot shrink, relabel, coalesce or replace any previously authorized scope.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "(ScopeSet, ScopeSet)", into = "(ScopeSet, ScopeSet)")]
pub struct Extension {
    expected: ScopeSet,
    desired: ScopeSet,
}

impl Extension {
    pub fn new(expected: ScopeSet, desired: ScopeSet) -> Result<Self> {
        if desired == expected || !desired.contains_set(&expected) {
            return Err(invalid(
                "catalog extension must preserve every exact prior scope and add a scope",
            ));
        }
        Ok(Self { expected, desired })
    }
    pub fn expected(&self) -> &ScopeSet {
        &self.expected
    }
    pub fn desired(&self) -> &ScopeSet {
        &self.desired
    }
}

impl TryFrom<(ScopeSet, ScopeSet)> for Extension {
    type Error = Error;
    fn try_from((expected, desired): (ScopeSet, ScopeSet)) -> Result<Self> {
        Self::new(expected, desired)
    }
}
impl From<Extension> for (ScopeSet, ScopeSet) {
    fn from(extension: Extension) -> Self {
        (extension.expected, extension.desired)
    }
}

/// A healthy refusal leaves the original collection and physical view intact.
/// Lost authority, malformed retries and uncertain cleanup remain errors.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Admission {
    Admitted,
    Blocked,
    Capacity,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(entries: &[(u64, &[u8])]) -> ScopeSet {
        ScopeSet::new(
            entries
                .iter()
                .map(|(table, prefix)| Scope::new(*table, prefix.to_vec()).unwrap())
                .collect(),
        )
        .unwrap()
    }

    #[test]
    fn extension_keeps_exact_identities_and_rejects_widening_shrinking_or_relabeling() {
        let original = set(&[(1, b"db/"), (2, b"")]);
        for desired in [
            original.clone(),
            set(&[(1, b"db/")]),
            set(&[(1, b""), (2, b"")]),
            set(&[(1, b"db/child/"), (2, b""), (3, b"")]),
            set(&[(1, b"other/"), (2, b""), (3, b"")]),
        ] {
            assert!(Extension::new(original.clone(), desired.clone()).is_err());
            let bytes = bincode::serialize(&(original.clone(), desired.clone())).unwrap();
            assert!(bincode::deserialize::<Extension>(&bytes).is_err());
            let json = serde_json::to_vec(&(original.clone(), desired)).unwrap();
            assert!(serde_json::from_slice::<Extension>(&json).is_err());
        }
        let desired = set(&[(3, b""), (2, b""), (1, b"db/")]);
        let extension = Extension::new(original.clone(), desired.clone()).unwrap();
        assert_eq!(extension.expected(), &original);
        assert_eq!(extension.desired(), &desired);
        assert_eq!(
            bincode::deserialize::<Extension>(&bincode::serialize(&extension).unwrap()).unwrap(),
            extension
        );
    }

    #[test]
    fn extension_wire_cannot_bypass_collection_budgets_or_overlap_checks() {
        let original = set(&[(1, b"a/")]);
        for desired in [
            vec![],
            vec![Scope::new(1, b"a/".to_vec()).unwrap(); 2],
            (0..=MAX_SCOPES)
                .map(|n| Scope::new(n as u64, vec![]).unwrap())
                .collect(),
        ] {
            let wire = bincode::serialize(&(original.clone(), desired)).unwrap();
            assert!(bincode::deserialize::<Extension>(&wire).is_err());
        }
        let huge = vec![
            Scope::new(1, b"a/".to_vec()).unwrap(),
            Scope::new(2, vec![1; MAX_SCOPE_PREFIX_BYTES]).unwrap(),
        ];
        assert!(
            bincode::deserialize::<Extension>(&bincode::serialize(&(original, huge)).unwrap())
                .is_err()
        );
    }
}
