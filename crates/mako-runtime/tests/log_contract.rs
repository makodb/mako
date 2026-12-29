#![cfg(feature = "replication")]
#[path = "../../sto-core/tests/protocol_support/log_contract.rs"]
mod log_contract;
use mako_runtime::{
    log::{LocalLog, MemoryLog, ReplicatedLog},
    migration::{Kind, Schema, TableSpec},
    storage::{CommitLog, Store},
};
use std::time::{Duration, Instant};
use sto_core::protocol::{journal::Transaction, redo::Row};

/// An empty participant of the engine that owns the live rows.
fn voter(store: &Store) -> impl FnMut(&Transaction) -> Vec<Row> {
    let mut worker = store.database.worker().unwrap();
    move |transaction| {
        let mut participant = worker.begin_participant(0).unwrap();
        participant.lock().unwrap();
        participant.validate().unwrap();
        let rows = participant
            .prepared_rows_for(transaction.id, transaction.commit_time)
            .unwrap();
        participant.retain();
        rows
    }
}

#[test]
fn all_three_backends_obey_the_same_transaction_log_contract() {
    log_contract::check(&MemoryLog::new(0), false, &mut |_| Vec::new());
    let schema = Schema::new(
        vec![TableSpec {
            id: 1,
            name: "rows".into(),
            kind: Kind::Governed,
            warehouse: false,
            initial_owner: 0,
        }],
        1,
        0,
    )
    .unwrap();
    let root = tempfile::tempdir().unwrap();
    let local = LocalLog::new(Duration::from_secs(5)).unwrap();
    let local_store = Store::new(0, false, local.clone()).unwrap();
    local
        .start_engine(
            raft_host::LocalConfig {
                initial_state: [0; 32],
                group: 17,
                directory: root.path().join("local/log"),
                create: true,
                sync_writes: true,
            },
            &local_store,
            schema.clone(),
            b"log-contract".to_vec(),
        )
        .unwrap();
    log_contract::check(&*local, true, &mut voter(&local_store));
    local.shutdown();

    let replicated = ReplicatedLog::new(Duration::from_secs(5)).unwrap();
    let replicated_store = Store::new(0, false, replicated.clone()).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    drop(listener);
    replicated
        .start_engine(
            raft_host::Config {
                group: 17,
                node: 1,
                listen: address.clone(),
                peers: vec![raft_host::Peer { id: 1, address, endpoint: String::new() }],
                directory: root.path().join("replicated/log"),
                create: true,
                election_timeout: Duration::from_millis(300),
                ..raft_host::Config::default()
            },
            &replicated_store,
            schema,
            b"log-contract".to_vec(),
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !replicated.ready() {
        assert!(Instant::now() < deadline, "Raft did not become ready");
        std::thread::sleep(Duration::from_millis(10));
    }
    log_contract::check(&*replicated, true, &mut voter(&replicated_store));
    replicated.shutdown();
}
