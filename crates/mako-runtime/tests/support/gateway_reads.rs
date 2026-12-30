//! Count only steady-state work. Database creation, election and the two
//! session opens are outside the intervals. All journals here use sync writes.
use mako_runtime::{
    client::Client, gateway, gateway_client::GatewayClient, migration::Schema,
    receiver::RunningShard, rpc::Network, storage::Store, wire::*,
};
use mako_sharding::gateway as core;
use std::{collections::BTreeMap, sync::Arc, time::Duration};

#[derive(Debug, PartialEq)]
pub(super) struct Counts {
    records: u64,
    journal: u64,
    application: Option<u64>,
}

pub(super) fn counts(store: &Store, status: raft_host::Status) -> Counts {
    assert!(status.healthy() && status.committed == status.applied);
    // Journal::persist increments durable_sequence once per RocksDB WAL
    // batch, including hard-state-only updates. A direct RocksDB application
    // writes one synchronous batch per advance of the applied position.
    // Masstree can defer and combine those writes, so count only its journal.
    let application = store.database.persistent().map(|db| {
        assert!(db.durable());
        let index = db.position().unwrap().index;
        assert_eq!(index, status.applied.index);
        index
    });
    Counts {
        records: status.applied.index,
        journal: status.durable_sequence,
        application,
    }
}

pub(super) fn exercise(
    store: &Arc<Store>,
    target: Target,
    schema: Arc<Schema>,
    observe: impl Fn() -> Vec<Counts>,
) {
    let network = Arc::new(Network::default());
    let server = RunningShard::start_with_gateway(
        store.clone(),
        network.clone(),
        &mako_test_ports::address(),
        2,
        1,
        16,
        gateway::Config {
            schema,
            endpoints: BTreeMap::new(),
            replicas: BTreeMap::new(),
            workers: 1,
        },
    )
    .unwrap();
    let timeout = Duration::from_secs(5);
    let mut sdk = GatewayClient::connect(server.address().into(), timeout).unwrap();
    sdk.session_id().unwrap();
    let mut client = Client::new(
        network.clone(),
        BTreeMap::new(),
        Stream { node: 0, worker: 0 },
        0,
        timeout,
    )
    .unwrap();
    let mut worker = store.database.worker().unwrap();
    client
        .run(store.clone(), &mut worker, |tx| {
            tx.mutate(&target, Mutation::Put, b"a", b"one")
        })
        .unwrap();

    let measure = |label: &str, records: u64, operation: &mut dyn FnMut()| {
        let before = observe();
        let saved = store.journal.entries().unwrap();
        eprintln!("start {label}");
        operation();
        let after = observe();
        eprintln!("end {label}");
        assert_eq!(before.len(), after.len());
        assert!(!after.is_empty());
        for (old, new) in before.iter().zip(&after) {
            let journal = new.journal - old.journal;
            let application = new.application.zip(old.application).map(|(a, b)| a - b);
            eprintln!(
                "{label} records={} journal_syncs={journal} application_syncs={application:?}",
                new.records - old.records
            );
            assert_eq!(new.records - old.records, records, "{label}");
            if records == 0 {
                assert_eq!(old, new, "{label}");
            } else {
                assert!(journal >= records, "{label}");
                if before.len() == 1 {
                    assert_eq!(journal + application.unwrap(), 8, "{label}");
                }
            }
        }
        if records == 0 {
            assert_eq!(store.journal.entries().unwrap(), saved, "{label}");
        }
    };
    measure("PUT", 4, &mut || {
        sdk.put(target.clone(), b"b", b"two").unwrap();
    });
    measure("GET", 0, &mut || {
        assert_eq!(sdk.get(target.clone(), b"a").unwrap().unwrap(), b"one");
    });
    measure("forwarded_GET", 0, &mut || {
        let request = GatewayRequest {
            client: 1 << 63,
            sequence: 1,
            session: 0,
            kind: core::GET,
            target: Some(target.clone()),
            key: b"b".to_vec(),
            value: vec![],
            forwarded: true,
        };
        let reply = network
            .call(server.address(), Message::Gateway(request), timeout)
            .unwrap();
        assert!(
            matches!(reply, Reply::Gateway(r) if r.outcome == core::COMMITTED && r.value == b"two")
        );
    });
    let scan = |tx: &mut mako_runtime::client::Transaction<'_, '_>| {
        tx.scan(&target, Bound::Unbounded, Bound::Unbounded, false, 2)
    };
    measure("scan", 0, &mut || {
        let rows = client
            .scan(
                store.clone(),
                &mut worker,
                &target,
                (Bound::Unbounded, Bound::Unbounded),
                false,
                2,
            )
            .unwrap();
        assert_eq!(
            (&rows[0].value[..], &rows[1].value[..]),
            (&b"one"[..], &b"two"[..])
        );
    });
    measure("read_transaction", 0, &mut || {
        client
            .run(store.clone(), &mut worker, |tx| {
                assert_eq!(tx.get(&target, b"a")?.unwrap(), b"one");
                assert_eq!(tx.get(&target, b"missing")?, None);
                assert_eq!(scan(tx)?[1].value, b"two");
                Ok(())
            })
            .unwrap();
    });
    measure("mixed_transaction", 4, &mut || {
        client
            .run(store.clone(), &mut worker, |tx| {
                let value = tx.get(&target, b"a")?.unwrap();
                tx.mutate(&target, Mutation::Put, b"b", &value)
            })
            .unwrap();
    });
}
