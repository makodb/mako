#![cfg(feature = "protocol")]
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use sto_core::protocol::{
    contracts::Transport, journal::MemoryLog, read_lease::Id, remote::Remotes, wire::*,
};

#[derive(Default)]
struct Network {
    events: Mutex<Vec<(String, Message, Duration)>>,
    failed_export: Mutex<Option<u32>>,
    wrong_reply: Mutex<bool>,
    wrong_export: Mutex<bool>,
    failed_close: Mutex<bool>,
    successors: Mutex<BTreeMap<u32, (ReadViewCheck, u64)>>,
    failed_successor: Mutex<Option<u32>>,
}
impl Transport for Network {
    fn find_leader(&self, _: u32, _: &ReplicaSet, _: Duration) -> Result<String> {
        panic!("retained handles must not rediscover authority")
    }
    fn call(&self, endpoint: &str, message: Message, timeout: Duration) -> Result<Reply> {
        self.events
            .lock()
            .unwrap()
            .push((endpoint.into(), message.clone(), timeout));
        let owner = if endpoint == "first" { 0 } else { 1 };
        Ok(match message {
            Message::OpenStream { .. } => Reply::OpenStream(Ok(100 + u64::from(owner))),
            Message::Participant(request) => {
                let result = match request.action {
                    Action::CaptureReadView { .. } | Action::Abort => Ok(Value::Done),
                    Action::CheckReadView { .. } => Ok(Value::ReadView(ReadViewCheck {
                        captured_generation: 7,
                        current_generation: 7,
                        captured_epoch: 3,
                        current_epoch: 3,
                        writers: 0,
                    })),
                    Action::ExportReadView { .. } => {
                        if *self.failed_export.lock().unwrap() == Some(owner) {
                            return Err(Error::new(ErrorCode::Transport, "export reply lost"));
                        }
                        Ok(Value::OwnedReadView(Id {
                            owner,
                            incarnation: if *self.wrong_export.lock().unwrap() {
                                0
                            } else {
                                400
                            },
                            serial: 7,
                        }))
                    }
                    _ => panic!("unexpected participant action"),
                };
                Reply::Participant(Response {
                    identity: request.identity,
                    result,
                })
            }
            Message::ReadView(request) => {
                if matches!(request.action, ReadViewAction::Close)
                    && *self.failed_close.lock().unwrap()
                {
                    return Err(Error::new(ErrorCode::Transport, "close reply lost"));
                }
                let mut id = request.id;
                if *self.wrong_reply.lock().unwrap() {
                    id.serial += 1;
                }
                let result = if request.action == ReadViewAction::CheckSuccessor {
                    if *self.failed_successor.lock().unwrap() == Some(owner) {
                        Err(Error::new(ErrorCode::Transport, "successor reply lost"))
                    } else {
                        Ok(self.successors.lock().unwrap().get(&owner).map_or(
                            ReadViewValue::Done,
                            |&(check, own_mutations)| ReadViewValue::Successor {
                                check,
                                own_mutations,
                            },
                        ))
                    }
                } else {
                    Ok(ReadViewValue::Done)
                };
                Reply::ReadView(ReadViewResponse { id, result })
            }
            _ => panic!("unexpected request"),
        })
    }
}
fn setup(net: Arc<Network>) -> (Remotes, Vec<u32>) {
    let mut remote = Remotes::new(
        net,
        Arc::new(BTreeMap::from([(0, "first".into()), (1, "second".into())])),
        BTreeMap::new(),
        Stream { node: 0, worker: 0 },
        Identity {
            incarnation: 3,
            attempt: 1,
            sequence: 0,
            term: 0,
        },
        Arc::new(MemoryLog::new(0)),
        Duration::from_secs(10),
    );
    let owners = remote.capture_read_view().unwrap();
    (remote, owners)
}
#[test]
fn partial_export_releases_known_handles_and_keeps_original_transaction_cleanup() {
    let net = Arc::new(Network::default());
    let (mut remote, owners) = setup(net.clone());
    *net.failed_export.lock().unwrap() = Some(1);
    assert!(remote.export_read_views(&owners).is_err());
    let events = net.events.lock().unwrap();
    assert!(events
        .iter()
        .any(|(endpoint, message, _)| endpoint == "first"
            && matches!(
                message,
                Message::ReadView(ReadViewRequest {
                    action: ReadViewAction::Close,
                    ..
                })
            )));
    drop(events);
    remote.abort().unwrap();
    let events = net.events.lock().unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|(_, message, _)| matches!(
                message,
                Message::Participant(Request {
                    action: Action::Abort,
                    ..
                })
            ))
            .count(),
        2
    );
}
#[test]
fn read_delivery_keeps_endpoints_and_rejects_mismatched_identity_and_membership() {
    let net = Arc::new(Network::default());
    let (mut remote, owners) = setup(net.clone());
    assert!(remote.export_read_views(&[0]).is_err());
    let views = remote.export_read_views(&owners).unwrap();
    views
        .all(
            ReadViewAction::Check,
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
    *net.wrong_reply.lock().unwrap() = true;
    assert_eq!(
        views
            .call(1, ReadViewAction::Check, Duration::from_secs(1))
            .unwrap_err()
            .code,
        ErrorCode::Transport
    );
    assert_eq!(
        views
            .call(2, ReadViewAction::Check, Duration::from_secs(1))
            .unwrap_err()
            .code,
        ErrorCode::RouteChanged
    );
    assert!(net
        .events
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, m, _)| matches!(m, Message::ReadView(_)))
        .all(
            |(endpoint, message, _)| matches!(message, Message::ReadView(r)
            if endpoint == if r.id.owner == 0 { "first" } else { "second" })
        ));
}
#[test]
fn export_identity_is_nonzero_and_close_visits_all_owners_with_one_budget() {
    let net = Arc::new(Network::default());
    let (mut remote, owners) = setup(net.clone());
    *net.wrong_export.lock().unwrap() = true;
    assert!(remote.export_read_views(&owners).is_err());
    *net.wrong_export.lock().unwrap() = false;
    let views = remote.export_read_views(&owners).unwrap();
    *net.failed_close.lock().unwrap() = true;
    drop(views);
    let events = net.events.lock().unwrap();
    let closes = events
        .iter()
        .filter(|(_, m, _)| {
            matches!(
                m,
                Message::ReadView(ReadViewRequest {
                    action: ReadViewAction::Close,
                    ..
                })
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(closes.len(), 2);
    assert!(closes[0].2 <= Duration::from_millis(500));
    assert!(closes[1].2 <= Duration::from_secs(1));
}

#[test]
fn successor_checks_keep_original_owners_and_distinguish_stale_views_from_pending_writers() {
    use sto_core::protocol::remote::SuccessorState;
    let net = Arc::new(Network::default());
    let facts = ReadViewCheck {
        captured_generation: 7,
        current_generation: 9,
        captured_epoch: 3,
        current_epoch: 3,
        writers: 0,
    };
    net.successors.lock().unwrap().extend([
        (0, (facts, 2)),
        (
            1,
            (
                ReadViewCheck {
                    current_generation: 7,
                    ..facts
                },
                0,
            ),
        ),
    ]);
    let (mut remote, owners) = setup(net.clone());
    let view = remote.export_read_views(&owners).unwrap();
    net.events.lock().unwrap().clear();
    let check = || view.successor_state(Instant::now() + Duration::from_secs(1));
    assert_eq!(
        view.successor_state(Instant::now()).unwrap_err().code,
        ErrorCode::Transport
    );
    assert_eq!(check().unwrap(), SuccessorState::Current);
    let events = net.events.lock().unwrap();
    assert_eq!(events.len(), 2);
    for (owner, (endpoint, message, timeout)) in events.iter().enumerate() {
        assert_eq!(endpoint, if owner == 0 { "first" } else { "second" });
        assert!(*timeout <= Duration::from_secs(1));
        assert!(matches!(message, Message::ReadView(ReadViewRequest {
            id: Id { owner: actual, incarnation: 400, serial: 7 }, action: ReadViewAction::CheckSuccessor,
        }) if *actual == owner as u32));
    }
    drop(events);
    net.successors
        .lock()
        .unwrap()
        .get_mut(&1)
        .unwrap()
        .0
        .writers = 1;
    assert_eq!(check().unwrap(), SuccessorState::WriterPending);
    net.successors
        .lock()
        .unwrap()
        .get_mut(&0)
        .unwrap()
        .0
        .current_generation += 1;
    assert_eq!(check().unwrap(), SuccessorState::Changed);
    net.successors.lock().unwrap().get_mut(&0).unwrap().0 = facts;
    net.successors
        .lock()
        .unwrap()
        .get_mut(&1)
        .unwrap()
        .0
        .current_epoch += 1;
    assert_eq!(check().unwrap_err().code, ErrorCode::Conflict);
    net.successors
        .lock()
        .unwrap()
        .get_mut(&1)
        .unwrap()
        .0
        .current_epoch = 3;
    *net.failed_successor.lock().unwrap() = Some(1);
    assert_eq!(check().unwrap_err().code, ErrorCode::Transport);
    *net.failed_successor.lock().unwrap() = None;
    *net.wrong_reply.lock().unwrap() = true;
    assert_eq!(check().unwrap_err().code, ErrorCode::Transport);
    *net.wrong_reply.lock().unwrap() = false;
    net.successors.lock().unwrap().remove(&1);
    assert_eq!(check().unwrap_err().code, ErrorCode::Transport);
    net.successors.lock().unwrap().insert(
        1,
        (
            ReadViewCheck {
                captured_generation: u64::MAX,
                current_generation: 0,
                writers: 0,
                ..facts
            },
            1,
        ),
    );
    assert_eq!(check().unwrap(), SuccessorState::Changed);
    drop(view);
    remote.abort().unwrap();
}

#[test]
fn catalog_publication_requires_every_original_participants_exact_mutation_count() {
    let net = Arc::new(Network::default());
    let facts = ReadViewCheck {
        captured_generation: 7, current_generation: 9,
        captured_epoch: 3, current_epoch: 3, writers: 0,
    };
    net.successors.lock().unwrap().extend([(0, (facts, 2)), (1, (facts, 2))]);
    let (mut remote, owners) = setup(net.clone());
    let view = remote.export_read_views(&owners).unwrap();
    let check = || view.catalog_publication(Instant::now() + Duration::from_secs(1));
    let published = check().unwrap().unwrap();
    assert_eq!(published.iter().map(|fact| (fact.owner, fact.epoch, fact.captured, fact.published)).collect::<Vec<_>>(),
        [(0, 3, 7, 9), (1, 3, 7, 9)]);
    for changed in [
        ReadViewCheck { current_generation: 10, ..facts },
        ReadViewCheck { current_epoch: 4, ..facts },
        ReadViewCheck { writers: 1, ..facts },
        ReadViewCheck { captured_generation: u64::MAX, current_generation: 1, ..facts },
    ] {
        net.successors.lock().unwrap().insert(1, (changed, 2));
        assert!(check().unwrap().is_none());
    }
    net.successors.lock().unwrap().insert(1, (facts, 2));
    *net.failed_successor.lock().unwrap() = Some(1);
    assert!(matches!(check(), Err(error) if error.code == ErrorCode::Transport));
    *net.failed_successor.lock().unwrap() = None;
    *net.wrong_reply.lock().unwrap() = true;
    assert!(matches!(check(), Err(error) if error.code == ErrorCode::Transport));
    drop(view);
    remote.abort().unwrap();
}
