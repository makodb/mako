#![cfg(feature = "protocol")]
use sto_core::clock::distributed::CommitTime;
use sto_core::clock::distributed::DistributedTerm;
use sto_core::clock::MakoTimestamp;
use sto_core::{
    limits::*,
    protocol::{
        journal::{self, Member, Record, Transaction, TransactionId},
        redo::Row,
        wire,
    },
};

fn prepare() -> Record {
    Record::Prepare {
        transaction: Transaction {
            version: journal::VERSION,
            id: TransactionId {
                coordinator: 0,
                worker: 0,
                incarnation: 1,
                attempt: 1,
                token: [0; 2],
            },
            commit_time: CommitTime::new(
                MakoTimestamp::new(10, 0, 1).unwrap(),
                DistributedTerm::new(0).unwrap(),
            ),
            durable: true,
            members: vec![Member {
                owner: 0,
                lease: 1,
                endpoints: vec!["node".into()],
            }],
        },
        rows: vec![
            Row {
                table: 1,
                key: b"a".to_vec(),
                value: Some(vec![]),
                commit_time: CommitTime::new(
                    MakoTimestamp::new(10, 0, 1).unwrap(),
                    DistributedTerm::new(0).unwrap(),
                ),
            },
            Row {
                table: 1,
                key: b"b".to_vec(),
                value: Some(vec![]),
                commit_time: CommitTime::new(
                    MakoTimestamp::new(10, 0, 1).unwrap(),
                    DistributedTerm::new(0).unwrap(),
                ),
            },
        ],
        receipt: None,
    }
}

#[test]
fn encoded_prepare_boundary_includes_metadata_and_is_atomic() {
    let mut record = prepare();
    let overhead = wire::encoded_size(&record).unwrap();
    let Record::Prepare { rows, .. } = &mut record else {
        unreachable!()
    };
    rows[0].value = Some(vec![3; MAX_VALUE]);
    rows[1].value = Some(vec![4; MAX_TRANSACTION_BYTES - overhead - MAX_VALUE]);
    assert_eq!(wire::encoded_size(&record).unwrap(), MAX_TRANSACTION_BYTES);
    let encoded = wire::encode(&record).unwrap();
    let decoded: Record = wire::decode(&encoded).unwrap();
    assert_eq!(record, decoded);
    let prepared = journal::transition(0, true, None, &decoded).unwrap();
    assert!(prepared.rows.is_empty(), "prepare cannot publish user data");
    let Record::Prepare { rows, .. } = &mut record else {
        unreachable!()
    };
    rows[1].value.as_mut().unwrap().push(5);
    assert_eq!(
        journal::transition(0, true, None, &record)
            .err()
            .unwrap()
            .code,
        wire::ErrorCode::Capacity
    );
}

#[test]
fn native_values_cross_old_boundary_and_reject_maximum_plus_one() {
    for size in [65_535, 65_536, 1024 * 1024, MAX_VALUE] {
        let row = Row {
            table: 1,
            key: b"key".to_vec(),
            value: Some(vec![7; size]),
            commit_time: CommitTime::new(
                MakoTimestamp::new(10, 0, 1).unwrap(),
                DistributedTerm::new(0).unwrap(),
            ),
        };
        row.validate().unwrap();
        assert_eq!(
            wire::decode::<Row>(&wire::encode(&row).unwrap()).unwrap(),
            row
        );
    }
    let row = Row {
        table: 1,
        key: b"key".to_vec(),
        value: Some(vec![7; MAX_VALUE + 1]),
        commit_time: CommitTime::new(
            MakoTimestamp::new(10, 0, 1).unwrap(),
            DistributedTerm::new(0).unwrap(),
        ),
    };
    assert!(row.validate().is_err());
}

#[test]
fn byte_buffer_optimization_preserves_the_existing_bincode_layout() {
    #[derive(serde::Serialize)]
    struct Plain {
        table: u16,
        key: Vec<u8>,
        value: Option<Vec<u8>>,
        commit_time: CommitTime,
    }
    let row = Row {
        table: 1,
        key: vec![0, 255],
        value: Some(vec![1, 2, 3]),
        commit_time: CommitTime::new(
            MakoTimestamp::new(10, 0, 1).unwrap(),
            DistributedTerm::new(0).unwrap(),
        ),
    };
    let plain = Plain {
        table: row.table,
        key: row.key.clone(),
        value: row.value.clone(),
        commit_time: row.commit_time,
    };
    assert_eq!(wire::encode(&row).unwrap(), wire::encode(&plain).unwrap());
}
