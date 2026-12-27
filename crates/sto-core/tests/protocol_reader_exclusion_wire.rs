#![cfg(feature = "protocol")]
use sto_core::protocol::{
    read_lease,
    wire::{self, Action, Value},
    write_reservations::Scope,
};

#[test]
fn exclusion_request_appends_a_tag_and_carries_the_exact_source_lease() {
    let source = read_lease::Id {
        owner: 3,
        incarnation: 17,
        serial: 19,
    };
    for source in [None, Some(source)] {
        let bytes =
            wire::encode(&(19u32, 3u32, Scope::new(1, b"db/".to_vec()).unwrap(), source)).unwrap();
        let request: Action = wire::decode(&bytes).unwrap();
        assert!(request.valid());
        assert_eq!(wire::encode(&request).unwrap(), bytes);
    }
}

#[test]
fn exclusion_reply_appends_a_tag_without_exposing_registry_gate_ids() {
    for state in 0u32..3 {
        let bytes = wire::encode(&(8u32, state)).unwrap();
        let reply: Value = wire::decode(&bytes).unwrap();
        assert_eq!(wire::encode(&reply).unwrap(), bytes);
    }
    assert!(wire::decode::<Value>(&wire::encode(&(8u32, 3u32)).unwrap()).is_err());
}

#[test]
fn exclusion_source_identity_and_scope_fail_closed() {
    for (owner, incarnation, serial) in [(4, 17, 19), (3, 0, 19), (3, 17, 0)] {
        let request = Action::ExcludeReaders {
            owner: 3,
            scope: Scope::new(1, b"db/".to_vec()).unwrap(),
            source: Some(read_lease::Id {
                owner,
                incarnation,
                serial,
            }),
        };
        let decoded: Action = wire::decode(&wire::encode(&request).unwrap()).unwrap();
        assert!(!decoded.valid());
    }
    let oversized = wire::encode(&(
        19u32,
        3u32,
        1u64,
        vec![0u8; wire::MAX_KEY + 1],
        None::<read_lease::Id>,
    ))
    .unwrap();
    assert!(wire::decode::<Action>(&oversized).is_err());
}
