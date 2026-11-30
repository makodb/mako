#![cfg(feature = "protocol")]
use sto_core::protocol::{
    wire::{self, Action, ConnectionLeaseId, Value},
    write_reservations::Scope,
};

#[test]
fn connection_exclusion_appends_distinct_request_and_reply_tags() {
    let source = ConnectionLeaseId {
        owner: 3,
        incarnation: 17,
        serial: 19,
    };
    for source in [None, Some(source)] {
        let bytes =
            wire::encode(&(23u32, 3u32, Scope::new(1, b"db/".to_vec()).unwrap(), source)).unwrap();
        let request: Action = wire::decode(&bytes).unwrap();
        assert!(request.valid());
        assert_eq!(wire::encode(&request).unwrap(), bytes);
    }
    for state in 0u32..3 {
        let bytes = wire::encode(&(10u32, state)).unwrap();
        let reply: Value = wire::decode(&bytes).unwrap();
        assert_eq!(wire::encode(&reply).unwrap(), bytes);
    }
    assert!(wire::decode::<Value>(&wire::encode(&(10u32, 3u32)).unwrap()).is_err());
}

#[test]
fn connection_exclusion_rejects_foreign_empty_and_oversized_sources() {
    for (owner, incarnation, serial) in [(4, 17, 19), (3, 0, 19), (3, 17, 0)] {
        let bytes = wire::encode(&(
            23u32,
            3u32,
            Scope::new(1, b"db/".to_vec()).unwrap(),
            Some(ConnectionLeaseId {
                owner,
                incarnation,
                serial,
            }),
        ))
        .unwrap();
        let request: Action = wire::decode(&bytes).unwrap();
        assert!(!request.valid());
    }
    let oversized = wire::encode(&(
        23u32,
        3u32,
        1u64,
        vec![0u8; wire::MAX_KEY + 1],
        None::<ConnectionLeaseId>,
    ))
    .unwrap();
    assert!(wire::decode::<Action>(&oversized).is_err());
}
