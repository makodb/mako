use raft_host::{MembershipChange, Peer};
use rocksdb_raft_service::{
    client::Client,
    config::Config,
    server::RunningServer,
    wire::{ErrorCode, Request, RequestId, Response},
};
use serde_json::json;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[test]
fn service_membership_rpc_grows_and_shrinks_a_running_group() {
    let root = std::env::temp_dir().join(format!("rocks-membership-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let listeners = (0..4)
        .map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap())
        .collect::<Vec<_>>();
    let addresses = listeners
        .iter()
        .map(|l| l.local_addr().unwrap().to_string())
        .collect::<Vec<_>>();
    let directory = json!([
        {"id":1,"raft":addresses[0],"client":addresses[1]},
        {"id":2,"raft":addresses[2],"client":addresses[3]}
    ]);
    let configs = (1..=2).map(|node| serde_json::from_value::<Config>(json!({
        "node":node,"listen":addresses[node * 2 - 1],"workers_per_group":1,
        "groups":[{"id":1,"data_path":root.join(format!("data-{node}")),
            "raft_path":root.join(format!("raft-{node}")),"raft_listen":addresses[node * 2 - 2],
            "peers":directory,"initial_voters":[1]}],
        "routing":{"version":1,"shards":[{"id":1,"peers":directory}],
            "tables":[{"id":1,"name":"items","boundaries":[{"start":[],"owner":1,"ownership_version":1}]}]}
    })).unwrap()).collect::<Vec<_>>();
    drop(listeners);
    let mut servers = vec![RunningServer::start(configs[0].clone(), true).unwrap()];
    let mut client = Client::new(Arc::new(configs[0].client_config()));
    let endpoint = client.wait_for_leader(1, Duration::from_secs(15)).unwrap();
    assert_eq!(endpoint, addresses[1]);
    client
        .call_endpoint(
            &endpoint,
            Request::CreateTable {
                group: 1,
                request: RequestId {
                    client: 77,
                    sequence: 1,
                },
                name: "items".into(),
            },
        )
        .unwrap();
    client
        .call_endpoint(&endpoint, Request::Checkpoint { group: 1 })
        .unwrap();
    let status = client
        .call_endpoint(&endpoint, Request::Status { group: 1 })
        .unwrap();
    let Response::Status {
        term, membership, ..
    } = status
    else {
        panic!("status response")
    };
    assert_eq!(membership.voters.len(), 1);
    let mut change = |change: MembershipChange| {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match client.call_endpoint(
                &endpoint,
                Request::ChangeMembership {
                    group: 1,
                    expected_term: term,
                    change: change.clone(),
                },
            ) {
                Ok(Response::MembershipChanged { membership, .. }) => return membership,
                Err(error) if error.code == ErrorCode::Busy => {
                    assert!(Instant::now() < deadline, "{error:?}");
                    std::thread::sleep(Duration::from_millis(20));
                }
                result => panic!("membership response: {result:?}"),
            }
        }
    };
    let added = change(MembershipChange::AddLearner(Peer {
        id: 2,
        address: addresses[2].clone(),
    }));
    assert_eq!(added.learners.len(), 1);
    servers.push(RunningServer::start(configs[1].clone(), true).unwrap());
    let promoted = change(MembershipChange::Promote(2));
    assert_eq!(promoted.voters.len(), 2);
    let removed = change(MembershipChange::Remove(2));
    assert_eq!(removed.voters.len(), 1);
    assert_eq!(removed.removed, vec![2]);
    let transaction = client
        .begin(
            1,
            RequestId {
                client: 77,
                sequence: 2,
            },
        )
        .unwrap();
    client
        .put(&transaction, "items", b"membership", b"works")
        .unwrap();
    assert!(matches!(
        client.commit(transaction).unwrap(),
        Response::Committed { .. }
    ));
    drop(client);
    drop(servers);
    std::fs::remove_dir_all(&root).unwrap();
}
