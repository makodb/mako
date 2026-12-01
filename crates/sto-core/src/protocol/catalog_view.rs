//! An alias view belongs to one original transaction and one exact catalog.
use super::{scope_set::Admission, wire::*, write_reservations::Scope};
use crate::clock::distributed::CommitTime;
use serde::{Deserialize, Serialize};

pub const MAX_VIEWS: usize = 128;
pub const MAX_DESCRIPTOR_BYTES: usize = 1024 * 1024;

/// Serials are never reused within an attempt, including after cancellation.
/// The request envelope supplies the transaction, lease, term and sequence.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "(u64, Scope)", into = "(u64, Scope)")]
pub struct Descriptor {
    serial: u64,
    scope: Scope,
}
impl Descriptor {
    pub fn new(serial: u64, scope: Scope) -> Result<Self> {
        if serial == 0 {
            return Err(Error::new(
                ErrorCode::Invalid,
                "catalog view serial must be nonzero",
            ));
        }
        Ok(Self { serial, scope })
    }
    pub fn serial(&self) -> u64 {
        self.serial
    }
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn bytes(&self) -> usize {
        16 + self.scope.prefix().len()
    }
}
impl TryFrom<(u64, Scope)> for Descriptor {
    type Error = Error;
    fn try_from((serial, scope): (u64, Scope)) -> Result<Self> {
        Self::new(serial, scope)
    }
}
impl From<Descriptor> for (u64, Scope) {
    fn from(view: Descriptor) -> Self {
        (view.serial, view.scope)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Operation {
    Capture,
    Check,
    Confirm,
    Cancel,
    Get {
        access: Access,
        #[serde(with = "serde_bytes")]
        key: Vec<u8>,
    },
    ScanPage {
        access: Access,
        #[serde(with = "serde_bytes")]
        request: Vec<u8>,
    },
}
impl Operation {
    pub fn valid(&self) -> bool {
        match self {
            Self::Get { key, .. } => key.len() <= MAX_KEY,
            Self::ScanPage { request, .. } => request.len() <= SCAN_REQUEST_CAPACITY,
            _ => true,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Reply {
    Admission(Admission),
    Check(ReadViewCheck),
    Done,
    Point {
        #[serde(with = "serde_bytes")]
        value: Option<Vec<u8>>,
        commit_time: CommitTime,
    },
    Page {
        #[serde(with = "serde_bytes")]
        bytes: Vec<u8>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn descriptors_validate_serials_without_coalescing_aliases() {
        let scope = Scope::new(1, b"db/".to_vec()).unwrap();
        assert!(Descriptor::new(0, scope.clone()).is_err());
        assert!(
            bincode::deserialize::<Descriptor>(&bincode::serialize(&(0u64, &scope)).unwrap())
                .is_err()
        );
        let first = Descriptor::new(1, scope.clone()).unwrap();
        let second = Descriptor::new(2, scope.clone()).unwrap();
        assert_ne!(first, second);
        assert_eq!(first.scope(), second.scope());
        assert_eq!(first.bytes(), 19);
        for view in [first, second, Descriptor::new(u64::MAX, scope).unwrap()] {
            assert_eq!(
                bincode::deserialize::<Descriptor>(&bincode::serialize(&view).unwrap()).unwrap(),
                view
            );
        }
    }
}
