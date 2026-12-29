//! HLC protocol envelopes reject the retired scalar format.
use sto_core::protocol::wire::{self, Message, Stream};

#[test]
fn v3_envelopes_preserve_tags_and_reject_old_scalar_versions() {
    let status = [3, 0, 0, 0, 1, 0, 0, 0];
    assert!(matches!(
        wire::decode::<Message>(&status).unwrap(),
        Message::ReplicaStatus
    ));
    assert_eq!(wire::encode(&Message::ReplicaStatus).unwrap(), status);
    let open = [
        3, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 7, 0, 0, 0, 11, 0, 0, 0, 0, 0, 0, 0,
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
    future[0] = 4;
    let mut old = status;
    old[0] = 2;
    assert!(wire::decode::<Message>(&old).is_err());
    assert!(wire::decode::<Message>(&future).is_err());
    assert!(wire::decode::<Message>(&[status.as_slice(), &[0]].concat()).is_err());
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
            token: [0; 2],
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
fn discovery_preserves_status_fields_and_uses_distinct_challenge_tags() {
    use wire::{ReplicaStatus, Reply};
    let message = Message::ConfirmLeader {
        owner: 3,
        group: 7,
        term: u64::MAX - 1,
        timeout_ms: 100,
    };
    let bytes = wire::encode(&message).unwrap();
    assert_eq!(&bytes[..8], &[3, 0, 0, 0, 18, 0, 0, 0]);
    let decoded: Message = wire::decode(&bytes).unwrap();
    assert!(matches!(decoded, Message::ConfirmLeader {
        owner: 3, group: 7, term, timeout_ms: 100
    } if term == u64::MAX - 1));
    let status = ReplicaStatus {
        owner: 3,
        group: Some(7),
        term: 12,
        leader_id: Some(9),
        leader_endpoint: Some("127.0.0.1:7001".into()),
        endpoints: vec!["127.0.0.1:7001".into(), "127.0.0.1:7002".into()],
        healthy: true,
        contact_age_ms: Some(17),
        durable_receipts: true,
        ..Default::default()
    };
    let bytes = wire::encode(&Reply::ReplicaStatus(status.clone())).unwrap();
    assert_eq!(&bytes[..8], &[3, 0, 0, 0, 1, 0, 0, 0]);
    let Reply::ReplicaStatus(decoded) = wire::decode(&bytes).unwrap() else {
        panic!("status")
    };
    assert_eq!(decoded.leader_id, Some(9));
    assert_eq!(decoded.leader_endpoint, status.leader_endpoint);
    assert_eq!(decoded.endpoints, status.endpoints);
    assert_eq!(decoded.contact_age_ms, Some(17));
    let bytes = wire::encode(&Reply::LeaderConfirmed(ReplicaStatus {
        leader: true,
        ..status
    }))
    .unwrap();
    assert_eq!(&bytes[..8], &[3, 0, 0, 0, 14, 0, 0, 0]);
    assert!(
        matches!(wire::decode(&bytes).unwrap(), Reply::LeaderConfirmed(s) if s.leader && s.healthy)
    );
}
