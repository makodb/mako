//! Connection-aware envelopes preserve tags and reject older protocol versions.
use sto_core::protocol::wire::{self, Message, Stream};

#[test]
fn catalog_extensions_append_tags_and_decode_only_strict_additive_transitions() {
    use sto_core::protocol::{scope_set::{Admission, Extension, ScopeSet}, write_reservations::Scope};
    let expected = ScopeSet::from(Scope::new(1, b"db/".to_vec()).unwrap());
    let desired = ScopeSet::new(vec![Scope::new(1, b"db/".to_vec()).unwrap(), Scope::new(2, vec![]).unwrap()]).unwrap();
    let extension = Extension::new(expected.clone(), desired.clone()).unwrap();
    for (action, tag) in [
        (wire::Action::PrepareCatalogExtension { owner: 3, extension: extension.clone() }, 25u32),
        (wire::Action::ConfirmCatalogExtension { owner: 3, extension: extension.clone() }, 26),
        (wire::Action::CancelCatalogExtension { owner: 3, extension: extension.clone() }, 27),
    ] {
        let bytes = wire::encode(&action).unwrap();
        assert_eq!(&bytes[4..8], &tag.to_le_bytes());
        assert_eq!(wire::decode::<wire::Action>(&bytes).unwrap(), action);
        for (from, to) in [(expected.clone(), expected.clone()), (desired.clone(), expected.clone())] {
            let malformed = wire::encode(&(tag, 3u32, (from, to))).unwrap();
            assert!(wire::decode::<wire::Action>(&malformed).is_err());
        }
        for end in 0..bytes.len() { assert!(wire::decode::<wire::Action>(&bytes[..end]).is_err()); }
    }
    for admission in [Admission::Admitted, Admission::Blocked, Admission::Capacity] {
        let value = wire::Value::CatalogExtension(admission);
        let bytes = wire::encode(&value).unwrap();
        assert_eq!(&bytes[4..8], &11u32.to_le_bytes());
        assert_eq!(wire::decode::<wire::Value>(&bytes).unwrap(), value);
    }
    assert!(wire::decode::<wire::Value>(&wire::encode(&(11u32, 3u32)).unwrap()).is_err());
}

#[test]
fn catalog_capture_appends_its_tag_and_validates_the_complete_scope_set() {
    use sto_core::protocol::{scope_set::ScopeSet, write_reservations::Scope};
    let scopes = ScopeSet::new(vec![
        Scope::new(2, vec![]).unwrap(),
        Scope::new(1, b"db/".to_vec()).unwrap(),
    ])
    .unwrap();
    let action = wire::Action::CaptureCatalogReadView { owner: 3, scopes };
    let bytes = wire::encode(&action).unwrap();
    assert_eq!(&bytes[4..8], &24u32.to_le_bytes());
    assert_eq!(wire::decode::<wire::Action>(&bytes).unwrap(), action);
    for scopes in [
        vec![],
        vec![
            Scope::new(1, vec![]).unwrap(),
            Scope::new(1, b"db/".to_vec()).unwrap(),
        ],
    ] {
        let bytes = wire::encode(&(24u32, 3u32, scopes)).unwrap();
        assert!(wire::decode::<wire::Action>(&bytes).is_err());
    }
    for end in 0..bytes.len() {
        assert!(wire::decode::<wire::Action>(&bytes[..end]).is_err());
    }
}

#[test]
fn v6_envelopes_preserve_tags_and_reject_older_versions() {
    let status = [6, 0, 0, 0, 1, 0, 0, 0];
    assert!(matches!(
        wire::decode::<Message>(&status).unwrap(),
        Message::ReplicaStatus
    ));
    assert_eq!(wire::encode(&Message::ReplicaStatus).unwrap(), status);
    let open = [
        6, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 7, 0, 0, 0, 11, 0, 0, 0, 0, 0, 0, 0,
    ];
    assert!(matches!(
        wire::decode::<Message>(&open).unwrap(),
        Message::OpenStream {
            stream: Stream { node: 3, worker: 7 },
            nonce: 11
        }
    ));
    assert_eq!(
        wire::encode(&Message::OpenStream {
            stream: Stream { node: 3, worker: 7 },
            nonce: 11,
        })
        .unwrap(),
        open
    );
    let mut future = status;
    future[0] = 7;
    let mut old = status;
    for version in [2, 3, 4, 5] {
        old[0] = version;
        assert!(wire::decode::<Message>(&old).is_err());
    }
    assert!(wire::decode::<Message>(&future).is_err());
    assert!(wire::decode::<Message>(&[status.as_slice(), &[0]].concat()).is_err());
}

#[test]
fn writer_claim_actions_append_tags_and_reject_invalid_claim_metadata() {
    use sto_core::protocol::write_reservations::{Acquisition, Claim, Id, Mode, Scope};
    use wire::{Action, Value};
    let id = Id {
        owner: 3,
        incarnation: 7,
        serial: 11,
    };
    for (action, tag) in [
        (Action::ExportReadView { owner: 3 }, 12u32),
        (
            Action::AcquireWriter {
                owner: 3,
                claim: Claim {
                    scope: Scope::new(1, vec![0, 0xff]).unwrap(),
                    mode: Mode::Reserved,
                },
            },
            13,
        ),
        (Action::CancelWriter { id }, 14),
        (
            Action::PromoteWriter {
                owner: 3,
                claim: Claim {
                    scope: Scope::new(1, vec![0, 0xff]).unwrap(),
                    mode: Mode::Reserved,
                },
            },
            15,
        ),
        (Action::ConfirmWriterPromotion { id }, 16),
        (Action::RevertWriterPromotion { id }, 17),
        (
            Action::CaptureScopedReadView {
                owner: 3,
                scope: Scope::new(1, vec![0, 0xff]).unwrap(),
            },
            18,
        ),
    ] {
        let bytes = wire::encode(&action).unwrap();
        assert_eq!(&bytes[4..8], &tag.to_le_bytes());
        assert_eq!(wire::decode::<Action>(&bytes).unwrap(), action);
    }
    for result in [
        Acquisition::Granted(id),
        Acquisition::Conflict,
        Acquisition::Capacity,
    ] {
        let value = Value::WriterClaim(result);
        let bytes = wire::encode(&value).unwrap();
        assert_eq!(&bytes[4..8], &7u32.to_le_bytes());
        assert_eq!(wire::decode::<Value>(&bytes).unwrap(), value);
    }
    for (prefix, mode) in [(vec![], 2u8), (vec![0u8; wire::MAX_KEY + 1], 0)] {
        for tag in [13u32, 15] {
            let bytes = wire::encode(&(tag, 3u32, 1u64, &prefix, mode)).unwrap();
            assert!(wire::decode::<Action>(&bytes).is_err());
        }
    }
    let oversized = wire::encode(&(18u32, 3u32, 1u64, vec![0u8; wire::MAX_KEY + 1])).unwrap();
    assert!(wire::decode::<Action>(&oversized).is_err());
}

#[test]
fn retained_view_variants_append_without_retagging_existing_transaction_operations() {
    use wire::{Action, TransactionAction, Value};
    for (action, tag) in [(Action::Abort, 7), (Action::Begin, 8)] {
        let bytes = [6, 0, 0, 0, tag, 0, 0, 0];
        assert_eq!(wire::encode(&action).unwrap(), bytes);
        assert_eq!(wire::decode::<Action>(&bytes).unwrap(), action);
    }
    assert_eq!(
        wire::encode(&TransactionAction::Lock).unwrap(),
        [6, 0, 0, 0, 0, 0, 0, 0]
    );
    let timestamp = sto_core::clock::MakoTimestamp::new(10, 11, 12).unwrap();
    let encoded = wire::encode(&Value::Timestamp(timestamp)).unwrap();
    assert_eq!(&encoded[..8], &[6, 0, 0, 0, 4, 0, 0, 0]);
    assert_eq!(&encoded[8..], &timestamp.to_be_bytes());
    assert_eq!(
        wire::decode::<Value>(&encoded).unwrap(),
        Value::Timestamp(timestamp)
    );
    for action in [
        Action::CaptureReadView { owner: 3 },
        Action::CheckReadView { owner: 4 },
        Action::Heartbeat { owner: 5 },
    ] {
        assert_eq!(
            wire::decode::<Action>(&wire::encode(&action).unwrap()).unwrap(),
            action
        );
    }
}

#[test]
fn scan_request_budget_fits_native_bounds_but_rejects_over_budget_envelopes() {
    use wire::{Access, Action, TableKey};
    let scan = |length| Action::ScanPage {
        access: Access {
            table: TableKey {
                table: 1,
                warehouse: 0,
            },
            route: None,
        },
        request: vec![0; length],
    };
    assert!(scan(3 * wire::MAX_KEY + 2 + 84 + 64).valid());
    assert!(scan(wire::SCAN_REQUEST_CAPACITY).valid());
    assert!(!scan(wire::SCAN_REQUEST_CAPACITY + 1).valid());
    let action = scan(wire::SCAN_REQUEST_CAPACITY);
    assert_eq!(
        wire::decode::<Action>(&wire::encode(&action).unwrap()).unwrap(),
        action
    );
}

#[test]
fn owned_view_envelopes_append_tags_and_bound_their_requests() {
    use sto_core::protocol::read_lease::Id;
    use wire::{
        Action, ReadViewAction, ReadViewRequest, ReadViewResponse, ReadViewValue, Reply, Value,
    };
    let id = Id {
        owner: 3,
        incarnation: 7,
        serial: 11,
    };
    assert_eq!(
        wire::encode(&Action::Heartbeat { owner: 5 }).unwrap(),
        [6, 0, 0, 0, 11, 0, 0, 0, 5, 0, 0, 0]
    );
    let export = Action::ExportReadView { owner: 3 };
    let bytes = wire::encode(&export).unwrap();
    assert_eq!(&bytes[4..8], &12u32.to_le_bytes());
    assert_eq!(wire::decode::<Action>(&bytes).unwrap(), export);
    let value = Value::OwnedReadView(id);
    let bytes = wire::encode(&value).unwrap();
    assert_eq!(&bytes[4..8], &6u32.to_le_bytes());
    assert_eq!(wire::decode::<Value>(&bytes).unwrap(), value);
    for action in [
        ReadViewAction::Check,
        ReadViewAction::Renew,
        ReadViewAction::Close,
    ] {
        let request = ReadViewRequest { id, action };
        let bytes = wire::encode(&Message::ReadView(request.clone())).unwrap();
        assert_eq!(&bytes[4..8], &12u32.to_le_bytes());
        let Message::ReadView(decoded) = wire::decode::<Message>(&bytes).unwrap() else {
            panic!("read view")
        };
        assert_eq!(decoded, request);
    }
    let response = ReadViewResponse {
        id,
        result: Ok(ReadViewValue::Done),
    };
    let bytes = wire::encode(&Reply::ReadView(response.clone())).unwrap();
    assert_eq!(&bytes[4..8], &10u32.to_le_bytes());
    let Reply::ReadView(decoded) = wire::decode::<Reply>(&bytes).unwrap() else {
        panic!("read view")
    };
    assert_eq!(decoded, response);
    let access = wire::Access {
        table: wire::TableKey {
            table: 1,
            warehouse: 0,
        },
        route: None,
    };
    assert!(!ReadViewAction::Get {
        access: access.clone(),
        key: vec![0; wire::MAX_KEY + 1]
    }
    .valid());
    for limit in [0, 4097, usize::MAX] {
        assert!(!ReadViewAction::Scan {
            access: access.clone(),
            lower: wire::Bound::Unbounded,
            upper: wire::Bound::Unbounded,
            reverse: false,
            limit
        }
        .valid());
    }
}

#[test]
fn completed_view_facts_append_tags_without_retagging_old_reads() {
    use wire::{ReadViewAction, ReadViewCheck, ReadViewValue};
    for (action, tag) in [
        (ReadViewAction::Check, 0u32),
        (ReadViewAction::Renew, 1),
        (ReadViewAction::Close, 2),
        (ReadViewAction::CheckSuccessor, 5),
    ] {
        let bytes = wire::encode(&action).unwrap();
        assert_eq!(&bytes[4..8], &tag.to_le_bytes());
        assert_eq!(wire::decode::<ReadViewAction>(&bytes).unwrap(), action);
    }
    let value = ReadViewValue::Successor {
        check: ReadViewCheck {
            captured_generation: u64::MAX - 2,
            current_generation: u64::MAX,
            captured_epoch: 7,
            current_epoch: 7,
            writers: 0,
        },
        own_mutations: 2,
    };
    let bytes = wire::encode(&value).unwrap();
    assert_eq!(&bytes[4..8], &3u32.to_le_bytes());
    assert_eq!(wire::decode::<ReadViewValue>(&bytes).unwrap(), value);
    assert_eq!(
        wire::encode(&ReadViewValue::Done).unwrap(),
        [6, 0, 0, 0, 0, 0, 0, 0]
    );
}

#[test]
fn hlc_and_epoch_survive_wire_and_journal_without_truncation() {
    use sto_core::clock::{
        distributed::{CommitTime, DistributedTerm},
        MakoTimestamp,
    };
    use sto_core::protocol::{
        journal::{self, Member, Record, Transaction, TransactionId},
        redo::Row,
    };
    let timestamp = MakoTimestamp::new((1u64 << 60) + 7, u32::MAX - 11, 129).unwrap();
    let time = CommitTime::new(timestamp, DistributedTerm::new(u32::MAX).unwrap());
    let bytes = wire::encode(&time).unwrap();
    assert_eq!(bytes.len(), 4 + CommitTime::ENCODED_LEN);
    assert_eq!(&bytes[4..20], &timestamp.to_be_bytes());
    assert_eq!(wire::decode::<CommitTime>(&bytes).unwrap(), time);
    let mut malformed = bytes.clone();
    malformed[16..20].fill(0);
    assert!(wire::decode::<CommitTime>(&malformed).is_err());
    assert!(wire::decode::<CommitTime>(&bytes[..8]).is_err());
    let transaction = Transaction {
        version: journal::VERSION,
        id: TransactionId {
            coordinator: 0,
            worker: 1,
            incarnation: 2,
            attempt: 3,
        },
        commit_time: time,
        durable: true,
        members: vec![Member {
            owner: 0,
            endpoints: vec!["local".into()],
            lease: 1,
        }],
    };
    let row = Row {
        table: 1,
        key: b"key".to_vec(),
        value: Some(b"value".to_vec()),
        commit_time: time,
    };
    let record = Record::Prepare {
        transaction: transaction.clone(),
        rows: vec![row.clone()],
        receipt: None,
    };
    let decoded: Record = wire::decode(&wire::encode(&record).unwrap()).unwrap();
    assert_eq!(decoded, record);
    assert!(journal::transition(0, true, None, &decoded).is_ok());
    let mut old = transaction.clone();
    old.version -= 1;
    assert!(journal::transition(0, true, None, &Record::Begin(old)).is_err());
    let mut mismatch = row;
    mismatch.commit_time = CommitTime::new(timestamp.with_origin(130).unwrap(), time.term());
    assert!(journal::transition(
        0,
        true,
        None,
        &Record::Prepare {
            transaction,
            rows: vec![mismatch],
            receipt: None
        }
    )
    .is_err());
}

#[test]
fn historical_requests_and_owned_views_preserve_full_hlc_metadata() {
    use sto_core::clock::{
        distributed::{CommitTime, DistributedTerm},
        MakoTimestamp,
    };
    use wire::{Access, Action, ReadViewValue, TableKey};
    let timestamp = MakoTimestamp::new((1 << 60) + 7, u32::MAX - 11, 129).unwrap();
    let access = Access {
        table: TableKey {
            table: 1,
            warehouse: 0,
        },
        route: None,
    };
    for (action, tag) in [
        (
            Action::SnapshotGet {
                access: access.clone(),
                key: vec![0, 255],
                timestamp,
            },
            20u32,
        ),
        (
            Action::SnapshotScanPage {
                access,
                request: vec![255, 0],
                timestamp,
            },
            21,
        ),
    ] {
        let bytes = wire::encode(&action).unwrap();
        assert_eq!(&bytes[4..8], &tag.to_le_bytes());
        assert_eq!(wire::decode::<Action>(&bytes).unwrap(), action);
    }
    let value = ReadViewValue::Point {
        value: None,
        commit_time: CommitTime::new(timestamp, DistributedTerm::new(u32::MAX).unwrap()),
    };
    let encoded = wire::encode(&value).unwrap();
    assert_eq!(wire::decode::<ReadViewValue>(&encoded).unwrap(), value);
}

#[test]
fn connection_capabilities_append_tags_and_have_no_data_access_actions() {
    use wire::{
        Action, ConnectionLeaseAction, ConnectionLeaseId, ConnectionLeaseRequest,
        ConnectionLeaseResponse, Reply, Value,
    };
    let id = ConnectionLeaseId {
        owner: 3,
        incarnation: 7,
        serial: 11,
    };
    let action = Action::ExportConnectionLease { owner: 3 };
    let encoded = wire::encode(&action).unwrap();
    assert_eq!(&encoded[4..8], &22u32.to_le_bytes());
    assert_eq!(wire::decode::<Action>(&encoded).unwrap(), action);
    let value = Value::ConnectionLease(id);
    let encoded = wire::encode(&value).unwrap();
    assert_eq!(&encoded[4..8], &9u32.to_le_bytes());
    assert_eq!(wire::decode::<Value>(&encoded).unwrap(), value);
    for action in [
        ConnectionLeaseAction::Check,
        ConnectionLeaseAction::Renew,
        ConnectionLeaseAction::Close,
    ] {
        let request = ConnectionLeaseRequest { id, action };
        let encoded = wire::encode(&Message::ConnectionLease(request.clone())).unwrap();
        assert_eq!(&encoded[4..8], &13u32.to_le_bytes());
        let Message::ConnectionLease(decoded) = wire::decode::<Message>(&encoded).unwrap() else {
            panic!("connection request")
        };
        assert_eq!(decoded, request);
    }
    let response = ConnectionLeaseResponse { id, result: Ok(()) };
    let encoded = wire::encode(&Reply::ConnectionLease(response.clone())).unwrap();
    assert_eq!(&encoded[4..8], &11u32.to_le_bytes());
    let Reply::ConnectionLease(decoded) = wire::decode::<Reply>(&encoded).unwrap() else {
        panic!("connection response")
    };
    assert_eq!(decoded, response);
    assert!(wire::decode::<ConnectionLeaseAction>(&wire::encode(&3u32).unwrap()).is_err());
}

#[test]
fn catalog_alias_views_append_tags_and_bind_every_reply_to_a_valid_descriptor() {
    use sto_core::protocol::{catalog_view::{Descriptor, Operation, Reply}, scope_set::Admission, write_reservations::Scope};
    use sto_core::clock::distributed::CommitTime;
    let scope = Scope::new(1, vec![0,255]).unwrap();
    let view = Descriptor::new(17, scope.clone()).unwrap();
    let access = wire::Access { table:wire::TableKey { table:1,warehouse:0 },route:None };
    let operations = [Operation::Capture,Operation::Check,Operation::Confirm,Operation::Cancel,
        Operation::Get { access:access.clone(),key:vec![0,255,0] },
        Operation::ScanPage { access:access.clone(),request:vec![255,0] }];
    for (tag, operation) in operations.into_iter().enumerate() {
        let action = wire::Action::CatalogView { owner:3,view:view.clone(),operation:operation.clone() };
        assert!(action.valid());
        let bytes=wire::encode(&action).unwrap();
        assert_eq!(&bytes[4..8],&28u32.to_le_bytes());
        assert_eq!(wire::decode::<wire::Action>(&bytes).unwrap(),action);
        assert_eq!(&wire::encode(&operation).unwrap()[4..8],&(tag as u32).to_le_bytes());
        for end in 0..bytes.len() { assert!(wire::decode::<wire::Action>(&bytes[..end]).is_err()); }
        let bad=wire::encode(&(28u32,3u32,(0u64,scope.clone()),operation)).unwrap();
        assert!(wire::decode::<wire::Action>(&bad).is_err());
    }
    for operation in [
        Operation::Get { access:access.clone(),key:vec![0;wire::MAX_KEY+1] },
        Operation::ScanPage { access,request:vec![0;wire::SCAN_REQUEST_CAPACITY+1] },
    ] { assert!(!wire::Action::CatalogView { owner:3,view:view.clone(),operation }.valid()); }
    let facts=wire::ReadViewCheck { captured_generation:7,current_generation:9,captured_epoch:11,current_epoch:11,writers:0 };
    for reply in [Reply::Admission(Admission::Admitted),Reply::Admission(Admission::Blocked),Reply::Admission(Admission::Capacity),Reply::Check(facts),Reply::Done,Reply::Point { value:Some(vec![0,255]),commit_time:CommitTime::ZERO },Reply::Page { bytes:vec![255,0] }] {
        let value=wire::Value::CatalogView { view:view.clone(),reply };
        let bytes=wire::encode(&value).unwrap();
        assert_eq!(&bytes[4..8],&12u32.to_le_bytes());
        assert_eq!(wire::decode::<wire::Value>(&bytes).unwrap(),value);
        for end in 0..bytes.len() { assert!(wire::decode::<wire::Value>(&bytes[..end]).is_err()); }
    }
    assert!(wire::decode::<wire::Value>(&wire::encode(&(12u32,(0u64,scope),Reply::Done)).unwrap()).is_err());
}
