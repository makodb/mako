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
                Reply::ReadView(ReadViewResponse {
                    id,
                    result: Ok(ReadViewValue::Done),
                })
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
