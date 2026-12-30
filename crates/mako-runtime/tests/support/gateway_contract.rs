use super::client::GatewayClient;
use sto_core::protocol::{contracts::Transport, wire::*};
use mako_sharding::{gateway, types::NO_SNAPSHOT};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

#[test]
fn a_resumed_gateway_key_cannot_fall_back_to_a_bare_identity() {
    use sto_core::protocol::sessions::SessionKey;
    struct Legacy;
    impl Transport for Legacy {
        fn call(&self, _: &str, message: Message, _: Duration) -> Result<Reply> {
            assert!(matches!(message, Message::OpenSession(Some(_))));
            Ok(Reply::Session(Ok(None)))
        }
    }
    let resume = |key: SessionKey| {
        GatewayClient::with_identity(
            Arc::new(Legacy),
            "node".into(),
            key,
            1,
            Duration::from_secs(1),
        )
        .unwrap()
        .session_id()
    };
    // Legacy IDs can have the same two high bits as a numbered ID.
    let id = u64::MAX;
    assert_eq!(resume(id.into()).unwrap(), id.into());
    let key = SessionKey { id, token: [1, 2] };
    assert_eq!(resume(key).unwrap_err().code, ErrorCode::Transport);
}

#[derive(Default)]
struct Receipts(Mutex<(Vec<GatewayRequest>, usize)>);
impl Transport for Receipts {
    fn call(&self, _: &str, message: Message, _: Duration) -> Result<Reply> {
        let Message::Gateway(request) = message else {
            panic!("gateway request expected")
        };
        let mut state = self.0.lock().unwrap();
        if state.0.is_empty() {
            state.1 += 1;
        } else {
            assert_eq!(
                state.0[0], request,
                "retry must retain exact identity, route and payload"
            );
        }
        state.0.push(request.clone());
        if state.0.len() == 1 {
            return Err(Error::new(
                ErrorCode::Transport,
                "reply lost after durable effect",
            ));
        }
        Ok(Reply::Gateway(GatewayResponse {
            client: request.client,
            sequence: request.sequence,
            snapshot_version: request
                .target
                .as_ref()
                .and_then(|t| t.access.route)
                .map_or(NO_SNAPSHOT, |r| r.snapshot_version),
            status: 0,
            outcome: gateway::COMMITTED,
            op_result: true,
            value: vec![],
        }))
    }
}

#[test]
fn gateway_loss_preserves_original_intent_until_exact_receipt_arrives() {
    let network = Arc::new(Receipts::default());
    let mut client = GatewayClient::with_identity(
        network.clone(),
        "node".into(),
        1 << 63,
        1,
        Duration::from_millis(5),
    )
    .unwrap();
    let target = Target {
        owner: 1,
        log_id: 1,
        access: Access {
            table: TableKey {
                table: 1,
                warehouse: 0,
            },
            route: Some(Route {
                owner: 1,
                ownership_version: 5,
                snapshot_version: 8,
            }),
        },
    };
    assert_eq!(
        client
            .put(target.clone(), b"key", b"stored")
            .unwrap_err()
            .code,
        ErrorCode::Transport
    );
    assert_eq!(
        client
            .put(target.clone(), b"key", b"different")
            .unwrap_err()
            .code,
        ErrorCode::Unknown
    );
    // An attempted GET cannot discard an unresolved mutation, even when
    // the next transport delivery would return a successful answer.
    assert_eq!(
        client.get(target.clone(), b"key").unwrap_err().code,
        ErrorCode::Unknown
    );
    assert_eq!(network.0.lock().unwrap().0.len(), 1);
    let mut moved = target.clone();
    moved.access.route.as_mut().unwrap().snapshot_version = 9;
    // A refreshed route cannot replace the retained route of this pending write.
    client.put(moved, b"key", b"stored").unwrap();
    let state = network.0.lock().unwrap();
    assert_eq!(state.0.len(), 2);
    assert_eq!(state.1, 1);
    assert_eq!(state.0[1].target, Some(target));
}

#[test]
fn session_open_discovery_and_delivery_share_one_gateway_deadline() {
    #[derive(Default)]
    struct Slow(Mutex<Vec<Duration>>);
    impl Transport for Slow {
        fn call(&self, _: &str, message: Message, timeout: Duration) -> Result<Reply> {
            self.0.lock().unwrap().push(timeout);
            let status = ReplicaStatus {
                group: Some(7),
                owner: 1,
                leader: true,
                healthy: true,
                term: 10,
                durable_receipts: true,
                ..Default::default()
            };
            if matches!(message, Message::Gateway(_)) {
                return Err(Error::new(ErrorCode::Transport, "lost reply"));
            }
            std::thread::sleep(Duration::from_millis(5));
            Ok(match message {
                Message::ReplicaStatus => Reply::ReplicaStatus(status),
                Message::ConfirmLeader {
                    owner: 1,
                    group: 7,
                    term: 10,
                    ..
                } => Reply::LeaderConfirmed(status),
                Message::OpenSession(None) => Reply::Session(Ok(None)),
                other => panic!("unexpected message {other:?}"),
            })
        }
    }
    let budget = Duration::from_secs(1);
    let net = Arc::new(Slow::default());
    let mut client = GatewayClient::connect(net.clone(), "127.0.0.1:1".into(), budget).unwrap();
    client
        .set_replicas(
            1,
            ReplicaSet {
                group: 7,
                endpoints: vec!["127.0.0.1:1".into()],
            },
        )
        .unwrap();
    assert_eq!(
        client.begin_session().unwrap_err().code,
        ErrorCode::Transport
    );
    let calls = net.0.lock().unwrap();
    assert!(calls.len() >= 4);
    assert_eq!(calls.len(), 4, "one status, one proof, open and delivery");
    assert!(
        *calls.last().unwrap() + Duration::from_millis(5 * (calls.len() - 1) as u64) <= budget,
        "{calls:?}"
    );
}

#[test]
fn proven_directory_survives_loss_of_the_original_gateway_seed() {
    use std::sync::atomic::{AtomicBool, Ordering};
    #[derive(Default)]
    struct Directory(AtomicBool);
    impl Transport for Directory {
        fn call(&self, address: &str, message: Message, _: Duration) -> Result<Reply> {
            let moved = self.0.load(Ordering::Acquire);
            if moved && address != "127.0.0.1:3" {
                return Err(Error::new(ErrorCode::Transport, "old seed offline"));
            }
            let leader = if moved { "127.0.0.1:3" } else { "127.0.0.1:2" };
            let status = ReplicaStatus {
                group: Some(7),
                owner: 1,
                leader: address == leader,
                healthy: true,
                leader_endpoint: Some(leader.into()),
                term: 10 + u64::from(moved),
                endpoints: vec!["127.0.0.1:2".into(), "127.0.0.1:3".into()],
                durable_receipts: true,
                ..Default::default()
            };
            match message {
                Message::ReplicaStatus => Ok(Reply::ReplicaStatus(status)),
                Message::ConfirmLeader {
                    owner: 1,
                    group: 7,
                    term,
                    ..
                } if status.leader && term == status.term => Ok(Reply::LeaderConfirmed(status)),
                Message::SessionLimits(None) if status.leader => {
                    Ok(Reply::SessionLimits(Ok(Default::default())))
                }
                other => panic!("unexpected {address} {other:?}"),
            }
        }
    }
    let net = Arc::new(Directory::default());
    let mut client =
        GatewayClient::connect(net.clone(), "127.0.0.1:1".into(), Duration::from_secs(1)).unwrap();
    client
        .set_replicas(
            1,
            ReplicaSet {
                group: 7,
                endpoints: vec!["127.0.0.1:1".into()],
            },
        )
        .unwrap();
    client.session_limits().unwrap();
    net.0.store(true, Ordering::Release);
    client.session_limits().unwrap();
}

fn read_target() -> Target {
    Target {
        owner: 1,
        log_id: 1,
        access: Access {
            table: TableKey {
                table: 1,
                warehouse: 0,
            },
            route: None,
        },
    }
}

fn success(request: &GatewayRequest, value: &[u8]) -> GatewayResponse {
    GatewayResponse {
        client: request.client,
        sequence: request.sequence,
        snapshot_version: NO_SNAPSHOT,
        status: 0,
        outcome: gateway::COMMITTED,
        op_result: true,
        value: value.to_vec(),
    }
}

#[test]
fn standalone_get_rediscovers_authority_and_reuses_the_unacknowledged_number() {
    use sto_core::protocol::sessions::SessionKey;
    const KEY: SessionKey = SessionKey {
        id: u64::MAX,
        token: [9, 7],
    };
    const FIRST: &str = "127.0.0.1:2";
    const NEXT: &str = "127.0.0.1:3";
    #[derive(Default)]
    struct Election(Mutex<Vec<GatewayRequest>>);
    impl Transport for Election {
        fn call(&self, address: &str, message: Message, _: Duration) -> Result<Reply> {
            let mut calls = self.0.lock().unwrap();
            let leader = if calls.is_empty() { FIRST } else { NEXT };
            let status = ReplicaStatus {
                group: Some(7),
                owner: 1,
                healthy: true,
                leader: address == leader,
                leader_endpoint: Some(leader.into()),
                term: if leader == FIRST { 10 } else { 11 },
                endpoints: vec![FIRST.into(), NEXT.into()],
                durable_receipts: true,
                ..Default::default()
            };
            match message {
                Message::ReplicaStatus => Ok(Reply::ReplicaStatus(status)),
                Message::ConfirmLeader { term, .. } if status.leader && term == status.term => {
                    Ok(Reply::LeaderConfirmed(status))
                }
                Message::OpenSession(None) if calls.is_empty() && status.leader => {
                    Ok(Reply::Session(Ok(Some(GatewaySession {
                        client: KEY,
                        group: 0,
                    }))))
                }
                Message::NumberedGateway {
                    request,
                    token,
                    acknowledged,
                } => {
                    assert!(status.leader);
                    assert_eq!(request.kind, gateway::GET);
                    assert_eq!(
                        (request.client, token, request.sequence, acknowledged),
                        (KEY.id, KEY.token, 1, 0)
                    );
                    calls.push(request.clone());
                    if calls.len() == 1 {
                        return Err(Error::new(ErrorCode::Unknown, "lost reply"));
                    }
                    assert_eq!(address, NEXT);
                    assert_eq!(calls[0], request);
                    Ok(Reply::Gateway(success(&request, b"newer")))
                }
                other => panic!("unexpected {address} {other:?}"),
            }
        }
    }

    let network = Arc::new(Election::default());
    let mut client =
        GatewayClient::connect(network.clone(), FIRST.into(), Duration::from_secs(1)).unwrap();
    client
        .set_replicas(
            1,
            ReplicaSet {
                group: 7,
                endpoints: vec![FIRST.into()],
            },
        )
        .unwrap();
    assert_eq!(client.get(read_target(), b"k").unwrap().unwrap(), b"newer");
    assert_eq!(network.0.lock().unwrap().len(), 2);
}

#[test]
fn standalone_get_can_retry_a_silent_session_resume_within_the_same_deadline() {
    use sto_core::protocol::sessions::SessionKey;
    const KEY: SessionKey = SessionKey {
        id: u64::MAX,
        token: [17, 9],
    };
    struct Resume(Mutex<Vec<Duration>>);
    impl Transport for Resume {
        fn call(&self, _: &str, message: Message, timeout: Duration) -> Result<Reply> {
            let mut calls = self.0.lock().unwrap();
            calls.push(timeout);
            match message {
                Message::OpenSession(Some((key, 7))) if key == KEY => {
                    if calls.len() == 1 {
                        std::thread::sleep(timeout);
                        return Err(Error::new(ErrorCode::Transport, "connection closed"));
                    }
                    Ok(Reply::Session(Ok(Some(GatewaySession {
                        client: KEY,
                        group: 0,
                    }))))
                }
                Message::NumberedGateway {
                    request,
                    acknowledged,
                    token,
                } => {
                    assert_eq!(request.kind, gateway::GET);
                    assert_eq!(
                        (request.client, token, request.sequence, acknowledged),
                        (KEY.id, KEY.token, 7, 6)
                    );
                    Ok(Reply::Gateway(success(&request, b"again")))
                }
                other => panic!("unexpected packet {other:?}"),
            }
        }
    }
    let transport = Arc::new(Resume(Mutex::new(Vec::new())));
    let budget = Duration::from_millis(500);
    let mut client =
        GatewayClient::with_identity(transport.clone(), "node".into(), KEY, 7, budget).unwrap();
    assert_eq!(client.get(read_target(), b"k").unwrap().unwrap(), b"again");
    let calls = transport.0.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert!(calls[0] <= budget / 2);
    assert!(calls[0] + calls[2] <= budget);
}

#[test]
fn lost_read_exhausts_one_deadline_and_leaves_the_next_number_free() {
    #[derive(Default)]
    struct Silent(Mutex<Vec<Duration>>);
    impl Transport for Silent {
        fn call(&self, _: &str, message: Message, timeout: Duration) -> Result<Reply> {
            let Message::Gateway(request) = message else {
                panic!("unexpected packet")
            };
            if request.kind == gateway::PUT {
                assert_eq!(request.sequence, 2);
                return Ok(Reply::Gateway(success(&request, &[])));
            }
            assert_eq!((request.sequence, request.kind), (1, gateway::GET));
            let mut calls = self.0.lock().unwrap();
            calls.push(timeout);
            if calls.len() == 1 {
                // Even a legacy gateway's ambiguous response must not
                // terminate a read or consume its number before the retry.
                let mut reply = success(&request, &[]);
                reply.outcome = gateway::ABORTED;
                return Ok(Reply::Gateway(reply));
            }
            std::thread::sleep(timeout);
            Err(Error::new(ErrorCode::Transport, "reply lost"))
        }
    }
    let network = Arc::new(Silent::default());
    let budget = Duration::from_millis(200);
    let mut client =
        GatewayClient::with_identity(network.clone(), "node".into(), 1 << 63, 1, budget).unwrap();
    let error = client.get(read_target(), b"k").unwrap_err();
    assert_eq!(error.code, ErrorCode::RouteChanged);
    assert!(error.message.contains("try again"));
    let calls = network.0.lock().unwrap();
    assert!(calls.len() >= 2);
    assert!(calls[1..].iter().sum::<Duration>() <= budget);
    drop(calls);
    client.put(read_target(), b"k", b"next").unwrap();
}

#[test]
fn grouped_get_fails_once_and_does_not_replay_its_group() {
    #[derive(Default)]
    struct Group(Mutex<Vec<u32>>);
    impl Transport for Group {
        fn call(&self, _: &str, message: Message, _: Duration) -> Result<Reply> {
            let Message::Gateway(request) = message else {
                panic!("unexpected packet")
            };
            let mut calls = self.0.lock().unwrap();
            calls.push(request.kind);
            assert_eq!(request.sequence, calls.len() as u64);
            assert_eq!(request.session, 1);
            if request.kind == gateway::GET {
                return Err(Error::new(ErrorCode::Closed, "disconnected"));
            }
            Ok(Reply::Gateway(success(&request, &[])))
        }
    }
    let network = Arc::new(Group::default());
    let mut client = GatewayClient::with_identity(
        network.clone(),
        "node".into(),
        1 << 63,
        1,
        Duration::from_secs(1),
    )
    .unwrap();
    client.begin_session().unwrap();
    let error = client.get(read_target(), b"k").unwrap_err();
    assert_eq!(error.code, ErrorCode::RouteChanged);
    assert!(error.message.contains("try again"));
    client.end_session(false).unwrap();
    assert_eq!(
        *network.0.lock().unwrap(),
        [gateway::BEGIN, gateway::GET, gateway::COMMIT]
    );
}
