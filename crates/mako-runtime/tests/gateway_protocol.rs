use mako_runtime::gateway_protocol as client;
use std::{sync::Mutex, time::Duration};
use sto_core::protocol::{contracts::Transport, wire::*};

#[test]
fn discovery_does_not_multiply_its_timeout_by_the_number_of_seeds() {
    #[derive(Default)]
    struct Offline(Mutex<Vec<Duration>>);
    impl Transport for Offline {
        fn call(&self, _: &str, message: Message, timeout: Duration) -> Result<Reply> {
            assert!(matches!(message, Message::ReplicaStatus));
            self.0.lock().unwrap().push(timeout);
            std::thread::sleep(timeout);
            Err(Error::new(ErrorCode::Transport, "timeout"))
        }
    }
    let group = ReplicaSet {
        group: 7,
        endpoints: (1..=8).map(|port| format!("127.0.0.1:{port}")).collect(),
    };
    let network = Offline::default();
    let budget = Duration::from_millis(40);
    assert!(network.find_leader(1, &group, budget).is_err());
    let calls = network.0.lock().unwrap();
    assert!(!calls.is_empty() && calls.iter().all(|d| !d.is_zero()));
    assert!(calls.iter().sum::<Duration>() <= budget, "{calls:?}");
}

#[path = "support/gateway_contract.rs"]
mod cases;

#[test]
fn discovery_caps_new_addresses_and_ignores_cycles_and_foreign_hints() {
    #[derive(Default)]
    struct Chain(Mutex<Vec<String>>);
    impl Transport for Chain {
        fn call(&self, address: &str, message: Message, _: Duration) -> Result<Reply> {
            assert!(matches!(message, Message::ReplicaStatus));
            let mut seen = self.0.lock().unwrap();
            assert!(!seen.iter().any(|s| s == address), "revisited {address}");
            seen.push(address.to_string());
            assert!(seen.len() <= 256, "unbounded discovery");
            let port = address
                .strip_prefix("127.0.0.1:")
                .unwrap()
                .parse::<u16>()
                .unwrap();
            assert!(!matches!(port, 700..=702));
            let mut status = ReplicaStatus {
                group: Some(7),
                owner: 1,
                durable_receipts: true,
                ..Default::default()
            };
            match port {
                1 => {
                    status.endpoints = vec![
                        "127.0.0.1:01".into(),
                        "127.0.0.1:2".into(),
                        "127.0.0.1:3".into(),
                        "127.0.0.1:4".into(),
                        "localhost:5".into(),
                        "0.0.0.0:6".into(),
                        "127.0.0.1:5".into(),
                    ]
                }
                2 => {
                    status.owner = 2;
                    status.endpoints = vec!["127.0.0.1:700".into()];
                }
                3 => {
                    status.group = Some(99);
                    status.endpoints = vec!["127.0.0.1:701".into()];
                }
                4 => {
                    status.durable_receipts = false;
                    status.endpoints = vec!["127.0.0.1:702".into()];
                }
                _ => status.endpoints = vec![format!("127.0.0.1:{}", port + 1)],
            }
            Ok(Reply::ReplicaStatus(status))
        }
    }
    let network = Chain::default();
    let group = ReplicaSet {
        group: 7,
        endpoints: vec!["127.0.0.1:1".into()],
    };
    let error = network
        .find_leader(1, &group, Duration::from_secs(1))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::RouteChanged);
    let seen = network.0.lock().unwrap();
    for port in 1..=6 {
        assert!(seen.contains(&format!("127.0.0.1:{port}")), "{seen:?}");
    }
}

#[test]
fn stale_leader_claim_needs_a_fresh_confirmation() {
    struct Cached;
    impl Transport for Cached {
        fn call(&self, _: &str, message: Message, _: Duration) -> Result<Reply> {
            if matches!(message, Message::ReplicaStatus) {
                return Ok(Reply::ReplicaStatus(ReplicaStatus {
                    group: Some(7),
                    owner: 1,
                    durable_receipts: true,
                    leader: true,
                    term: 4,
                    healthy: true,
                    ..Default::default()
                }));
            }
            Err(Error::new(ErrorCode::RouteChanged, "isolated leader"))
        }
    }
    let group = ReplicaSet {
        group: 7,
        endpoints: vec!["127.0.0.1:1".into()],
    };
    assert!(Cached
        .find_leader(1, &group, Duration::from_secs(1))
        .is_err());
}

#[test]
fn discovery_reserves_time_for_the_next_seed_and_checks_the_proof_identity() {
    #[derive(Default)]
    struct Cluster(Mutex<Vec<u16>>);
    impl Transport for Cluster {
        fn call(&self, address: &str, message: Message, timeout: Duration) -> Result<Reply> {
            let port = address.rsplit_once(':').unwrap().1.parse::<u16>().unwrap();
            let mut status = ReplicaStatus {
                group: Some(7),
                owner: 1,
                term: 4,
                healthy: true,
                leader: port > 2,
                durable_receipts: true,
                ..Default::default()
            };
            match message {
                Message::ReplicaStatus => {
                    self.0.lock().unwrap().push(port);
                    if port == 1 {
                        std::thread::sleep(timeout);
                        return Err(Error::new(ErrorCode::Transport, "seed unreachable"));
                    }
                    if port == 2 {
                        status.endpoints = (3..=7).map(|p| format!("127.0.0.1:{p}")).collect();
                        status.leader_endpoint = Some("127.0.0.1:6".into());
                    }
                    Ok(Reply::ReplicaStatus(status))
                }
                Message::ConfirmLeader {
                    owner: 1,
                    group: 7,
                    term: 4,
                    ..
                } => {
                    match port {
                        3 => status.group = Some(8),
                        4 => status.owner = 2,
                        5 => status.healthy = false,
                        6 => status.term = 5,
                        7 => (),
                        _ => panic!("challenged a follower"),
                    }
                    Ok(Reply::LeaderConfirmed(status))
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }
    let net = Cluster::default();
    let group = ReplicaSet {
        group: 7,
        endpoints: vec!["127.0.0.1:1".into(), "127.0.0.1:2".into()],
    };
    assert_eq!(
        net.find_leader(1, &group, Duration::from_millis(300))
            .unwrap(),
        "127.0.0.1:7"
    );
    let seen = net.0.lock().unwrap();
    assert_eq!(&seen[..3], &[1, 2, 6]);
    assert_eq!(seen.len(), 7);
}
