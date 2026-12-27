//! An alias view belongs to one original transaction and one exact catalog.
use super::{
    scope_set::Admission,
    wire::*,
    write_reservations::{Mode, Scope},
};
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
    StageWriter {
        attempt: u64,
        mode: Mode,
    },
    CheckWriter {
        attempt: u64,
    },
    ConfirmWriter {
        attempt: u64,
    },
    CancelWriter {
        attempt: u64,
    },
    Mutate {
        access: Access,
        mutation: Mutation,
        #[serde(with = "serde_bytes")]
        key: Vec<u8>,
        #[serde(with = "serde_bytes")]
        value: Vec<u8>,
    },
    Export,
    ExcludeReaders { source: Option<super::read_lease::Id> },
    ExportConnection,
    ExcludeConnections { source: Option<ConnectionLeaseId> },
    /// Immutable base identity for a confirmed capture, with no exported lease.
    Snapshot,
}
impl Operation {
    pub fn valid(&self) -> bool {
        match self {
            Self::ExcludeReaders { source } => source.is_none_or(|id| id.incarnation != 0 && id.serial != 0),
            Self::ExcludeConnections { source } => source.is_none_or(|id| id.incarnation != 0 && id.serial != 0),
            Self::Get { key, .. } => key.len() <= MAX_KEY,
            Self::ScanPage { request, .. } => request.len() <= SCAN_REQUEST_CAPACITY,
            Self::StageWriter { attempt, .. }
            | Self::CheckWriter { attempt }
            | Self::ConfirmWriter { attempt }
            | Self::CancelWriter { attempt } => {
                *attempt != 0 && *attempt <= crate::catalog::adoption::MAX_ATTEMPT
            }
            Self::Mutate { key, value, .. } => key.len() <= MAX_KEY && value.len() <= MAX_VALUE,
            _ => true,
        }
    }
}

/// Pending owns only tentative native/claim changes. AlreadyWritable retains
/// earlier admission and must never become this round's cancellation target.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum WriterAdmission {
    Pending,
    AlreadyWritable,
    SnapshotChanged,
    WriterBusy,
    Capacity,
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
    Writer {
        attempt: u64,
        admission: WriterAdmission,
    },
    WriterDone {
        attempt: u64,
    },
    Mutated {
        changed: bool,
    },
    Exported(super::read_lease::Id),
    ReaderExclusion(super::reader_exclusion::Admission),
    ConnectionExported(ConnectionLeaseId),
    ConnectionExclusion(super::reader_exclusion::Admission),
    Snapshot { incarnation: u64, epoch: u64, generation: u64 },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_identity_preserves_incarnation_and_captured_counters_on_wire() {
        assert!(Operation::Snapshot.valid());
        let encoded = bincode::serialize(&Operation::Snapshot).unwrap();
        assert_eq!(bincode::deserialize::<Operation>(&encoded).unwrap(), Operation::Snapshot);
        let reply = Reply::Snapshot { incarnation: 19, epoch: 2, generation: 37 };
        let encoded = bincode::serialize(&reply).unwrap();
        assert_eq!(bincode::deserialize::<Reply>(&encoded).unwrap(), reply);
        assert_ne!(reply, Reply::Snapshot { incarnation: 20, epoch: 2, generation: 37 });
    }
    #[test]
    fn alias_connection_wire_tags_preserve_owner_and_validate_lease_identity() {
        let id = ConnectionLeaseId { owner: 7, incarnation: 19, serial: 23 };
        for (operation, tag) in [(Operation::ExportConnection, 13u32), (Operation::ExcludeConnections { source: Some(id) }, 14)] {
            let bytes = bincode::serialize(&operation).unwrap();
            assert_eq!(&bytes[..4], &tag.to_le_bytes());
            assert_eq!(bincode::deserialize::<Operation>(&bytes).unwrap(), operation);
        }
        for (reply, tag) in [(Reply::ConnectionExported(id), 10u32), (Reply::ConnectionExclusion(super::super::reader_exclusion::Admission::Pending), 11)] {
            let bytes = bincode::serialize(&reply).unwrap();
            assert_eq!(&bytes[..4], &tag.to_le_bytes());
            assert_eq!(bincode::deserialize::<Reply>(&bytes).unwrap(), reply);
        }
        for owner in [7, 8] {
            assert_eq!(Action::CatalogView { owner,
                view: Descriptor::new(1, Scope::new(1, vec![]).unwrap()).unwrap(),
                operation: Operation::ExcludeConnections { source: Some(id) } }.valid(), owner == 7);
        }
        for invalid in [ConnectionLeaseId { incarnation: 0, ..id }, ConnectionLeaseId { serial: 0, ..id }] {
            assert!(!Operation::ExcludeConnections { source: Some(invalid) }.valid());
        }
    }

    #[test]
    fn alias_exclusion_round_trips_identity_and_validates_source_owner() {
        let id = super::super::read_lease::Id { owner: 7, incarnation: 19, serial: 23 };
        let operation = Operation::ExcludeReaders { source: Some(id) };
        let bytes = bincode::serialize(&operation).unwrap();
        assert_eq!(&bytes[..4], &12u32.to_le_bytes());
        assert_eq!(bincode::deserialize::<Operation>(&bytes).unwrap(), operation);
        let reply = Reply::ReaderExclusion(super::super::reader_exclusion::Admission::Pending);
        let bytes = bincode::serialize(&reply).unwrap();
        assert_eq!(&bytes[..4], &9u32.to_le_bytes());
        assert_eq!(bincode::deserialize::<Reply>(&bytes).unwrap(), reply);
        for owner in [7, 8] {
            assert_eq!(Action::CatalogView { owner,
                view: Descriptor::new(1, Scope::new(1, vec![]).unwrap()).unwrap(),
                operation: operation.clone() }.valid(), owner == 7);
        }
        for id in [super::super::read_lease::Id { incarnation: 0, ..id },
            super::super::read_lease::Id { serial: 0, ..id }] {
            assert!(!Operation::ExcludeReaders { source: Some(id) }.valid());
        }
    }
    #[test]
    fn alias_export_appends_wire_tags_and_round_trips_exact_lease_identity() {
        let operation = bincode::serialize(&Operation::Export).unwrap();
        assert_eq!(operation, 11u32.to_le_bytes());
        let id = super::super::read_lease::Id { owner: 7, incarnation: 19, serial: 23 };
        let reply = bincode::serialize(&Reply::Exported(id)).unwrap();
        assert_eq!(&reply[..4], &8u32.to_le_bytes());
        assert_eq!(bincode::deserialize::<Reply>(&reply).unwrap(), Reply::Exported(id));
        assert_eq!(bincode::serialize(&Reply::Mutated { changed: true }).unwrap()[..4], 7u32.to_le_bytes());
    }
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

    #[test]
    fn writer_controls_validate_attempt_bounds_and_preserve_wire_identity() {
        for attempt in [
            0,
            1,
            crate::catalog::adoption::MAX_ATTEMPT,
            crate::catalog::adoption::MAX_ATTEMPT + 1,
            u64::MAX,
        ] {
            for operation in [
                Operation::StageWriter {
                    attempt,
                    mode: Mode::Reserved,
                },
                Operation::CheckWriter { attempt },
                Operation::ConfirmWriter { attempt },
                Operation::CancelWriter { attempt },
            ] {
                assert_eq!(
                    operation.valid(),
                    attempt != 0 && attempt <= crate::catalog::adoption::MAX_ATTEMPT
                );
                let decoded: Operation =
                    bincode::deserialize(&bincode::serialize(&operation).unwrap()).unwrap();
                assert_eq!(decoded, operation);
                assert_eq!(decoded.valid(), operation.valid());
            }
        }
        for admission in [
            WriterAdmission::Pending,
            WriterAdmission::AlreadyWritable,
            WriterAdmission::SnapshotChanged,
            WriterAdmission::WriterBusy,
            WriterAdmission::Capacity,
        ] {
            let reply = Reply::Writer {
                attempt: 17,
                admission,
            };
            assert_eq!(
                bincode::deserialize::<Reply>(&bincode::serialize(&reply).unwrap()).unwrap(),
                reply
            );
            assert_ne!(
                reply,
                Reply::Writer {
                    attempt: 18,
                    admission
                }
            );
        }
        for (tag, operation) in [
            Operation::Capture,
            Operation::Check,
            Operation::Confirm,
            Operation::Cancel,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                &bincode::serialize(&operation).unwrap()[..4],
                &(tag as u32).to_le_bytes()
            );
        }
    }

    #[test]
    fn alias_mutations_obey_existing_key_and_value_limits() {
        let mut operation = Operation::Mutate {
            access: Access {
                table: TableKey {
                    table: 1,
                    warehouse: 0,
                },
                route: None,
            },
            mutation: Mutation::Put,
            key: vec![0; MAX_KEY],
            value: vec![0; MAX_VALUE],
        };
        assert!(operation.valid());
        let Operation::Mutate { key, .. } = &mut operation else {
            unreachable!()
        };
        key.push(0);
        assert!(!operation.valid());
        let Operation::Mutate { key, value, .. } = &mut operation else {
            unreachable!()
        };
        key.pop();
        value.push(0);
        assert!(!operation.valid());
    }
}
