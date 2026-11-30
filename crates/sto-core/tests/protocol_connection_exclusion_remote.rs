#![cfg(feature = "protocol")]
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use sto_core::protocol::{
    contracts::Transport, journal::MemoryLog, reader_exclusion::Admission, remote::Remotes,
    wire::*, write_reservations::Scope,
};

struct Network {
    replies: [Admission; 3],
    fault: Option<(usize, bool)>,
    requests: Mutex<Vec<Request>>,
}
impl Transport for Network {
    fn call(&self, endpoint: &str, message: Message, _: Duration) -> Result<Reply> {
        let owner: usize = endpoint.parse().unwrap();
        match message {
            Message::OpenStream { .. } => Ok(Reply::OpenStream(Ok(100 + owner as u64))),
            Message::Participant(request) => {
                assert_eq!(request.identity.incarnation, 100 + owner as u64);
                let exclusion = matches!(&request.action, Action::ExcludeConnections { .. });
                self.requests.lock().unwrap().push(request.clone());
                let value = if exclusion {
                    if self.fault == Some((owner, false)) {
                        return Err(Error::new(ErrorCode::Transport, "lost exclusion reply"));
                    }
                    if self.fault == Some((owner, true)) {
                        Value::Done
                    } else {
                        Value::ConnectionExclusion(self.replies[owner])
                    }
                } else {
                    assert!(matches!(request.action, Action::Begin | Action::Abort));
                    Value::Done
                };
                Ok(Reply::Participant(Response {
                    identity: request.identity,
                    result: Ok(value),
                }))
            }
            _ => panic!("unexpected message"),
        }
    }
}
fn setup(replies: [Admission; 3], fault: Option<(usize, bool)>) -> (Remotes, Arc<Network>) {
    let network = Arc::new(Network {
        replies,
        fault,
        requests: Mutex::new(vec![]),
    });
    let mut remotes = Remotes::new(
        network.clone(),
        Arc::new(BTreeMap::from([
            (0, "0".into()),
            (1, "1".into()),
            (2, "2".into()),
        ])),
        BTreeMap::new(),
        Stream { node: 0, worker: 7 },
        Identity {
            incarnation: 90,
            attempt: 2,
            sequence: 0,
            term: 0,
        },
        Arc::new(MemoryLog::new(0)),
        Duration::from_millis(10),
    );
    for owner in 0..3 {
        remotes.call(owner, Action::Begin).unwrap();
    }
    network.requests.lock().unwrap().clear();
    (remotes, network)
}
fn sources() -> BTreeMap<u32, ConnectionLeaseId> {
    (0..3)
        .map(|owner| {
            (
                owner,
                ConnectionLeaseId {
                    owner,
                    incarnation: 71,
                    serial: 80 + u64::from(owner),
                },
            )
        })
        .collect()
}

#[test]
fn typed_refusals_reach_every_original_owner_and_keep_exact_sources() {
    let modes = [Admission::Granted, Admission::Pending, Admission::Capacity];
    let scope = Scope::new(1, b"db/".to_vec()).unwrap();
    let sources = sources();
    for a in modes {
        for b in modes {
            for c in modes {
                for sources in [None, Some(&sources)] {
                    let replies = [a, b, c];
                    let (mut remotes, network) = setup(replies, None);
                    let result = remotes
                        .exclude_connections(&[0, 1, 2], &scope, sources)
                        .unwrap();
                    let expected = if replies.contains(&Admission::Capacity) {
                        Admission::Capacity
                    } else if replies.contains(&Admission::Pending) {
                        Admission::Pending
                    } else {
                        Admission::Granted
                    };
                    assert_eq!(result, expected);
                    let requests = network.requests.lock().unwrap();
                    assert_eq!(requests.len(), 3);
                    for (owner, request) in requests.iter().enumerate() {
                        assert_eq!(request.identity.attempt, 2);
                        assert_eq!(request.identity.sequence, 2);
                        assert_eq!(
                            request.action,
                            Action::ExcludeConnections {
                                owner: owner as u32,
                                scope: scope.clone(),
                                source: sources.map(|s| s[&(owner as u32)])
                            }
                        );
                    }
                    drop(requests);
                    assert_eq!(
                        remotes
                            .exclude_connections(&[0, 1, 2], &scope, sources)
                            .unwrap(),
                        expected
                    );
                    assert!(
                        network.requests.lock().unwrap()[3..]
                            .iter()
                            .all(|r| r.identity.sequence == 3)
                    );
                }
            }
        }
    }
}

#[test]
fn changed_membership_or_source_identity_is_refused_before_any_request() {
    let scope = Scope::new(1, b"db/".to_vec()).unwrap();
    let (mut remotes, network) = setup([Admission::Granted; 3], None);
    for owners in [vec![], vec![0, 1], vec![0, 1, 3], vec![2, 1, 0]] {
        assert!(remotes.exclude_connections(&owners, &scope, None).is_err());
    }
    for invalid in 0..4 {
        let mut sources = sources();
        match invalid {
            0 => {
                sources.remove(&1);
            }
            1 => sources.get_mut(&1).unwrap().owner = 2,
            2 => sources.get_mut(&1).unwrap().incarnation = 0,
            _ => sources.get_mut(&1).unwrap().serial = 0,
        }
        assert!(
            remotes
                .exclude_connections(&[0, 1, 2], &scope, Some(&sources))
                .is_err()
        );
    }
    assert!(network.requests.lock().unwrap().is_empty());
}

#[test]
fn a_lost_or_malformed_exclusion_reply_is_an_error_without_automatic_replay() {
    let scope = Scope::new(1, b"db/".to_vec()).unwrap();
    for owner in 0..3 {
        for malformed in [false, true] {
            let (mut remotes, network) = setup([Admission::Granted; 3], Some((owner, malformed)));
            assert_eq!(
                remotes
                    .exclude_connections(&[0, 1, 2], &scope, None)
                    .unwrap_err()
                    .code,
                ErrorCode::Transport
            );
            let requests = network.requests.lock().unwrap();
            assert_eq!(requests.len(), owner + 1);
            assert!(
                requests
                    .iter()
                    .all(|r| matches!(r.action, Action::ExcludeConnections { .. }))
            );
            assert_eq!(remotes.owners(), vec![0, 1, 2]);
        }
    }
}
