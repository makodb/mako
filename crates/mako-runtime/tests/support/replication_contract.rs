use mako_runtime::{
    client::Client,
    log::{LocalLog, ReplicatedLog},
    migration::{Kind, Schema, TableSpec},
    rpc::Network,
    storage::Store,
    wire::*,
};
use raft_host::{Config, Peer};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use sto_core::clock::distributed::CommitTime;
use sto_core::clock::distributed::DistributedTerm;
#[path = "replicated_sessions.rs"]
mod sessions;

struct Replica {
    log: Arc<ReplicatedLog>,
    store: Arc<Store>,
    backing: Arc<dyn mako_storage_api::PersistentApplication>,
}
impl Replica {
    fn schema() -> Arc<Schema> {
        Schema::new(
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
        .unwrap()
    }
    fn start(root: &Path, config: Config) -> Self {
        let schema = Self::schema();
        let log = ReplicatedLog::new(Duration::from_secs(5)).unwrap();
        let store = Store::with_engine(0, false, log.clone(), super::database(root, 0)).unwrap();
        {
            let mut loader = store.database.worker().unwrap();
            store.open(&mut loader, target().access.table, 1).unwrap();
        }
        let backing = store
            .database
            .persistent()
            .unwrap_or_else(|| mako_storage_rocksdb::backing(root, 0, config.sync_writes).unwrap());
        log.start_materialized(
            config,
            &store,
            schema,
            b"one table".to_vec(),
            backing.clone(),
            Default::default(),
        )
        .unwrap();
        Self {
            log,
            store,
            backing,
        }
    }
    // Inspect the persisted cut without granting follower admission.
    fn transactions(&self) -> BTreeMap<Vec<u8>, Vec<u8>> {
        self.log.flush().unwrap();
        self.backing
            .metadata()
            .unwrap()
            .into_iter()
            .filter(|(key, _)| key.first() == Some(&2))
            .collect()
    }
    fn client(&self) -> Client {
        Client::new(
            Arc::new(Network::default()),
            BTreeMap::new(),
            Stream { node: 0, worker: 0 },
            0,
            Duration::from_secs(5),
        )
        .unwrap()
    }
    fn try_put(&self, key: &[u8], value: &[u8]) -> Result<()> {
        let mut worker = self.store.database.worker().unwrap();
        self.client()
            .run(self.store.clone(), &mut worker, |tx| {
                tx.mutate(&target(), Mutation::Put, key, value)?;
                Ok(())
            })
    }
    fn put(&self, key: &[u8], value: &[u8]) {
        self.try_put(key, value).unwrap()
    }
    fn try_read(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let mut worker = self.store.database.worker().unwrap();
        self.client()
            .run(self.store.clone(), &mut worker, |tx| tx.get(&target(), key))
    }
    fn read(&self, key: &[u8]) -> Option<Vec<u8>> {
        self.try_read(key).unwrap()
    }
}
impl Drop for Replica {
    fn drop(&mut self) {
        self.store.shutdown();
        self.log.shutdown();
    }
}
fn target() -> Target {
    Target {
        owner: 0,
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
fn wait(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !condition() {
        assert!(Instant::now() < deadline, "replica progress deadline");
        std::thread::sleep(Duration::from_millis(10));
    }
}
// Leader discovery may briefly reject admission while an apply owns the health
// snapshot. This fixture tests failover/receipts, so retry only the confirmed
// RouteChanged abort. Unknown must never replay a coordinator body.
fn retry_aborted<T>(mut run: impl FnMut() -> Result<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match run() {
            Ok(value) => return value,
            Err(error) if error.code == ErrorCode::RouteChanged => {
                assert!(
                    Instant::now() < deadline,
                    "coordinator admission deadline: {error:?}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("coordinator transaction failed: {error:?}"),
        }
    }
}

// An election during a journal write can leave its result Unknown.
// Let a single request finish in one term. Followers still replicate
// and vote. Release them between requests and discover the leader anew.
struct Followers(Vec<raft_host::Host>);
impl Followers {
    fn hold(&mut self, host: &raft_host::Host) -> Result<()> {
        match host.defer_election(Instant::now() + Duration::from_secs(20), false) {
            Ok(()) => self.0.push(host.clone()),
            Err(raft_host::HostError::Unavailable(_)) if host.status().is_leader => {
                return Err(Error::new(ErrorCode::RouteChanged, "leader changed"));
            }
            Err(error) => panic!("could not defer election on follower: {error:?}"),
        }
        Ok(())
    }
}
impl Drop for Followers {
    fn drop(&mut self) {
        for host in &self.0 {
            host.defer_election(Instant::now(), false).unwrap();
        }
    }
}
fn request_leader(replicas: &[Option<Replica>]) -> Result<(usize, Followers)> {
    let changed = || Error::new(ErrorCode::RouteChanged, "election in progress");
    let (i, term) = replicas
        .iter()
        .enumerate()
        .find_map(|(i, r)| Some((i, r.as_ref()?.log.host().unwrap().leader_term()?)))
        .ok_or_else(changed)?;
    for replica in replicas.iter().flatten() {
        let status = replica.log.host().unwrap().status();
        assert!(status.failure.is_none(), "{status:?}");
        if status.term != term || status.leader != Some(i as u16 + 1) {
            return Err(changed());
        }
    }
    let mut followers = Followers(Vec::new());
    for (j, replica) in replicas.iter().enumerate() {
        if let Some(replica) = replica.as_ref().filter(|_| j != i) {
            followers.hold(replica.log.host().unwrap())?;
        }
    }
    let host = replicas[i].as_ref().unwrap().log.host().unwrap();
    if host.leader_term() != Some(term) {
        return Err(changed());
    }
    Ok((i, followers))
}
fn on_elected<T>(
    replicas: &[Option<Replica>],
    mut operation: impl FnMut(usize, &Replica) -> Result<T>,
) -> T {
    retry_aborted(|| {
        let (i, _followers) = request_leader(replicas)?;
        operation(i, replicas[i].as_ref().unwrap())
    })
}

fn resolve_gateway<T>(mut operation: impl FnMut() -> Result<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match operation() {
            Ok(value) => return value,
            Err(error)
                if matches!(
                    error.code,
                    ErrorCode::RouteChanged | ErrorCode::Unknown | ErrorCode::Transport
                ) =>
            {
                // Discovery and forwarding can lag a local leader election.
                // The caller retains its client and exact intent, so unresolved
                // requests keep their identity. Terminal aborts still fail.
                assert!(
                    Instant::now() < deadline,
                    "gateway progress deadline: {error:?}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("gateway request failed: {error:?}"),
        }
    }
}
fn config(root: &Path, id: u16, peers: &[Peer], create: bool) -> Config {
    Config {
        group: 37,
        node: id,
        peers: peers.to_vec(),
        listen: peers[id as usize - 1].address.clone(),
        directory: root.join(format!("raft-{id}")),
        create,
        election_timeout: Duration::from_millis(400),
        heartbeat_interval: Duration::from_millis(30),
        rpc_timeout: Duration::from_millis(200),
        ..Config::default()
    }
}
fn peers(n: u16) -> Vec<Peer> {
    (1..=n)
        .map(|id| Peer {
            id,
            address: mako_test_ports::address(),
            endpoint: String::new(),
        })
        .collect()
}

#[test]
fn native_raft_commit_checkpoint_and_restart_recover_engine() {
    let root = tempfile::tempdir().unwrap();
    let peers = peers(1);
    let replica = Replica::start(
        &root.path().join("rows"),
        config(root.path(), 1, &peers, true),
    );
    wait(|| replica.log.host().unwrap().status().is_leader);
    replica.put(b"a", b"committed");
    replica.put(b"deleted", b"temporary");
    {
        let mut worker = replica.store.database.worker().unwrap();
        replica
            .client()
            .run(replica.store.clone(), &mut worker, |tx| {
                tx.mutate(&target(), Mutation::Remove, b"deleted", b"")?;
                Ok(())
            })
            .unwrap();
    }
    let checkpoint = replica.log.host().unwrap().checkpoint().unwrap();
    assert!(checkpoint.index >= 4);
    assert_eq!(replica.read(b"a").as_deref(), Some(b"committed".as_slice()));
    drop(replica);
    let recovered = Replica::start(
        &root.path().join("rows"),
        config(root.path(), 1, &peers, false),
    );
    wait(|| recovered.log.host().unwrap().status().is_leader);
    assert_eq!(
        recovered.read(b"a").as_deref(),
        Some(b"committed".as_slice())
    );
    assert_eq!(recovered.read(b"deleted"), None);
    recovered.put(b"a", b"after restart");
    assert_eq!(
        recovered.read(b"a").as_deref(),
        Some(b"after restart".as_slice())
    );
}

#[test]
fn native_replicas_fail_over_and_install_a_checkpoint_for_a_missing_peer() {
    let root = tempfile::tempdir().unwrap();
    let peers = peers(3);
    let mut replicas: Vec<_> = (1..=3)
        .map(|id| {
            Some(Replica::start(
                &root.path().join(format!("rows-{id}")),
                config(root.path(), id, &peers, true),
            ))
        })
        .collect();
    let (writer, position) = on_elected(&replicas, |i, r| {
        r.try_put(b"a", b"before failure")?;
        Ok((i, r.log.host().unwrap().status().applied.index))
    });
    wait(|| {
        replicas.iter().all(|replica| {
            replica
                .as_ref()
                .unwrap()
                .log
                .host()
                .unwrap()
                .status()
                .applied
                .index
                >= position
        })
    });
    let offline = (writer + 1) % 3;
    drop(replicas[offline].take());
    // The missing peer must rejoin as a follower and the checkpoint
    // author must still be leader when we crash it below.
    let (first, mut followers, checkpoint) = retry_aborted(|| {
        let (first, followers) = request_leader(&replicas)?;
        let replica = replicas[first].as_ref().unwrap();
        replica.try_put(b"b", b"checkpoint state")?;
        let checkpoint = replica.log.host().unwrap().checkpoint().unwrap();
        Ok((first, followers, checkpoint))
    });
    let id = offline as u16 + 1;
    let returning = Replica::start(
        &root.path().join(format!("rows-{id}")),
        config(root.path(), id, &peers, false),
    );
    followers.hold(returning.log.host().unwrap()).unwrap();
    replicas[offline] = Some(returning);
    wait(|| {
        replicas[offline]
            .as_ref()
            .unwrap()
            .log
            .host()
            .unwrap()
            .status()
            .applied
            .index
            >= checkpoint.index
    });
    // Followers are never admitted to execute transactions against a stale tree.
    assert!(replicas[offline].as_ref().unwrap().store.protect().is_err());
    let expected = replicas[first].as_ref().unwrap().transactions();
    assert_eq!(expected.len(), 2);
    for value in expected.values() {
        let entry: sto_core::protocol::journal::Entry = decode(value).unwrap();
        let participant = entry.participant.unwrap();
        assert!(participant.rows.is_none() && participant.rows_digest.is_some());
    }
    for replica in replicas.iter().flatten() {
        wait(|| replica.log.host().unwrap().status().applied.index >= checkpoint.index);
        assert_eq!(replica.transactions(), expected);
    }
    drop(replicas[first].take());
    drop(followers);
    let read = |key: &[u8]| {
        on_elected(&replicas, |next, r| {
            assert_ne!(first, next);
            r.try_read(key)
        })
    };
    assert_eq!(read(b"a").as_deref(), Some(b"before failure".as_slice()));
    assert_eq!(read(b"b").as_deref(), Some(b"checkpoint state".as_slice()));
    on_elected(&replicas, |_, r| r.try_put(b"a", b"after failover"));
    assert_eq!(read(b"a").as_deref(), Some(b"after failover".as_slice()));
}

#[test]
fn lost_quorum_before_prepare_never_installs_and_rejects_new_admission() {
    let root = tempfile::tempdir().unwrap();
    let peers = peers(3);
    let mut replicas: Vec<_> = (1..=3)
        .map(|id| {
            Some(Replica::start(
                &root.path().join(format!("rows-{id}")),
                config(root.path(), id, &peers, true),
            ))
        })
        .collect();
    wait(|| {
        replicas.iter().any(|replica| {
            replica
                .as_ref()
                .unwrap()
                .log
                .host()
                .unwrap()
                .status()
                .is_leader
        })
    });
    let leader = replicas
        .iter()
        .position(|replica| {
            replica
                .as_ref()
                .unwrap()
                .log
                .host()
                .unwrap()
                .status()
                .is_leader
        })
        .unwrap();
    let store = replicas[leader].as_ref().unwrap().store.clone();
    let log = replicas[leader].as_ref().unwrap().log.clone();
    let mut client = replicas[leader].as_ref().unwrap().client();
    let mut worker = store.database.worker().unwrap();
    let mut tx = client.begin(store.clone(), &mut worker).unwrap();
    tx.mutate(&target(), Mutation::Put, b"uncertain", b"installed")
        .unwrap();
    for (index, replica) in replicas.iter_mut().enumerate() {
        if index != leader {
            drop(replica.take());
        }
    }
    assert!(matches!(
        tx.commit().unwrap_err().code,
        ErrorCode::RouteChanged | ErrorCode::Unknown
    ));
    assert!(store.protect().is_err());
    // Quorum loss before prepare needs no post-install fault: no Commit was
    // proposed, and the retained leadership permit now refuses admission.
    assert!(!log.host().unwrap().status().is_leader || log.health().is_ok());
    assert!(client.begin(store.clone(), &mut worker).is_err());
    drop(worker);
}

#[cfg(feature = "test-hooks")]
#[test]
fn discovery_requires_fresh_authority_and_status_expires_without_contact() {
    use mako_runtime::receiver::RunningShard;
    use sto_core::protocol::contracts::CommitLog;
    let root = tempfile::tempdir().unwrap();
    let peers = peers(3);
    let replicas: Vec<_> = (1..=3)
        .map(|id| {
            Replica::start(
                &root.path().join(format!("rows-{id}")),
                config(root.path(), id, &peers, true),
            )
        })
        .collect();
    let network = Arc::new(Network::default());
    let servers: Vec<_> = replicas
        .iter()
        .map(|replica| {
            RunningShard::start(
                replica.store.clone(),
                network.clone(),
                &mako_test_ports::address(),
                1,
                1,
                16,
            )
            .unwrap()
        })
        .collect();
    let host = |i: usize| replicas[i].log.host().unwrap();
    let current = || (0..3).find(|&i| host(i).status().is_leader);
    wait(|| current().is_some());
    let old = current().unwrap();
    let stale = servers[old].address().to_owned();
    host(old)
        .read_barrier(host(old).status().term, Duration::from_secs(5))
        .unwrap();
    host(old).set_isolated(true);
    // Even within the grace period for status, a cached leader bit is insufficient.
    let only_old = ReplicaSet {
        group: 37,
        endpoints: vec![stale.clone()],
    };
    assert!(network
        .find_leader(0, &only_old, Duration::from_millis(200))
        .is_err());
    let others: Vec<_> = (0..3).filter(|&i| i != old).collect();
    wait(|| others.iter().any(|&i| host(i).status().is_leader));
    let new = *others
        .iter()
        .find(|&&i| host(i).status().is_leader)
        .unwrap();
    let both = ReplicaSet {
        group: 37,
        endpoints: vec![stale, servers[new].address().into()],
    };
    assert_eq!(
        network
            .find_leader(0, &both, Duration::from_secs(3))
            .unwrap(),
        servers[new].address()
    );
    wait(|| !replicas[old].log.replica_status(0).healthy);
    assert!(!replicas[old].log.ready());
    assert!(replicas[old]
        .log
        .replica_status(0)
        .stalled
        .unwrap()
        .contains("majority"));
    host(old).set_isolated(false);
    wait(|| replicas[old].log.ready() && !host(old).status().is_leader);
    host(old).set_isolated(true);
    wait(|| !replicas[old].log.replica_status(0).healthy);
    assert!(!replicas[old].log.ready());
    assert!(replicas[old]
        .log
        .replica_status(0)
        .stalled
        .unwrap()
        .contains("leader"));
    host(old).set_isolated(false);
    wait(|| replicas[old].log.ready() && replicas[old].log.replica_status(0).healthy);
}

#[test]
fn clients_discover_new_leaders_and_recover_durable_gateway_receipts() {
    use mako_runtime::{gateway, gateway_client::GatewayClient, receiver::RunningShard};
    let root = tempfile::tempdir().unwrap();
    let peers = peers(3);
    let mut replicas: Vec<_> = (1..=3)
        .map(|id| {
            Some(Replica::start(
                &root.path().join(format!("rows-{id}")),
                config(root.path(), id, &peers, true),
            ))
        })
        .collect();
    let network = Arc::new(Network::default());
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
    let mut servers: Vec<_> = replicas
        .iter()
        .map(|replica| {
            Some(
                RunningShard::start_with_gateway(
                    replica.as_ref().unwrap().store.clone(),
                    network.clone(),
                    &mako_test_ports::address(),
                    2,
                    1,
                    16,
                    gateway::Config {
                        replicas: BTreeMap::new(),
                        schema: schema.clone(),
                        endpoints: BTreeMap::new(),
                        workers: 1,
                    },
                )
                .unwrap(),
            )
        })
        .collect();
    let group = ReplicaSet {
        group: 37,
        endpoints: servers
            .iter()
            .map(|server| server.as_ref().unwrap().address().to_owned())
            .collect(),
    };
    let leader = |replicas: &[Option<Replica>]| {
        replicas.iter().position(|replica| {
            replica
                .as_ref()
                .is_some_and(|replica| replica.log.host().unwrap().status().is_leader)
        })
    };
    wait(|| leader(&replicas).is_some());
    let mut opener =
        GatewayClient::connect(group.endpoints[0].clone(), Duration::from_secs(5)).unwrap();
    opener.set_replicas(0, group.clone()).unwrap();
    let identity: sto_core::protocol::sessions::SessionKey =
        resolve_gateway(|| opener.session_id());
    let mut grouped =
        GatewayClient::connect(group.endpoints[0].clone(), Duration::from_secs(5)).unwrap();
    grouped.set_replicas(0, group.clone()).unwrap();
    resolve_gateway(|| grouped.begin_session());
    let sdk = || {
        let mut sdk = GatewayClient::with_identity(
            network.clone(),
            group.endpoints[0].clone(),
            identity,
            1,
            Duration::from_secs(5),
        )
        .unwrap();
        sdk.set_replicas(0, group.clone()).unwrap();
        sdk
    };
    let mut original = sdk();
    assert!(resolve_gateway(|| original.insert(
        target(),
        b"receipt",
        b"original"
    )));
    on_elected(&replicas, |_, r| r.try_put(b"receipt", b"new value"));
    let local_log = LocalLog::new(Duration::from_secs(5)).unwrap();
    let local = Store::with_engine(
        1,
        false,
        local_log.clone(),
        super::database(&root.path().join("coordinator-data"), 1),
    )
    .unwrap();
    let mut worker = local.database.worker().unwrap();
    local.open(&mut worker, target().access.table, 1).unwrap();
    let local_target = Target {
        owner: 1,
        ..target()
    };
    let proxy_schema = Schema::new(
        vec![TableSpec {
            id: 1,
            name: "rows".into(),
            kind: Kind::Governed,
            warehouse: false,
            initial_owner: 0,
        }],
        2,
        0,
    )
    .unwrap();
    local_log
        .start_engine(
            raft_host::LocalConfig {
                initial_state: [0; 32],
                group: 1,
                directory: root.path().join("coordinator-log"),
                create: true,
                sync_writes: true,
            },
            &local,
            proxy_schema.clone(),
            b"coordinator".to_vec(),
        )
        .unwrap();
    let proxy = RunningShard::start_with_gateway(
        local.clone(),
        network.clone(),
        &mako_test_ports::address(),
        2,
        1,
        16,
        gateway::Config {
            schema: proxy_schema,
            endpoints: BTreeMap::new(),
            replicas: BTreeMap::from([(0, group.clone())]),
            workers: 1,
        },
    )
    .unwrap();
    let mut forwarded =
        GatewayClient::connect(proxy.address().to_owned(), Duration::from_secs(5)).unwrap();
    // A forwarded transaction that loses its term can stay unresolved.
    // Hold only during the call. The proxy must still discover the leader.
    resolve_gateway(|| {
        let (_, _followers) = request_leader(&replicas)?;
        forwarded.put(target(), b"forwarded", b"before failover")
    });
    let mut coordinator = Client::new(
        network.clone(),
        BTreeMap::new(),
        Stream { node: 1, worker: 0 },
        0,
        Duration::from_secs(5),
    )
    .unwrap();
    coordinator.set_replicas(0, group.clone()).unwrap();
    let (first, followers) = retry_aborted(|| {
        // Crash the leader that accepted the two-shard transaction.
        let election = request_leader(&replicas)?;
        coordinator.run(local.clone(), &mut worker, |tx| {
            tx.mutate(&target(), Mutation::Put, b"remote", b"first leader")?;
            tx.mutate(&local_target, Mutation::Put, b"local", b"first leader")?;
            Ok(())
        })?;
        Ok(election)
    });
    let committed = replicas[first]
        .as_ref()
        .unwrap()
        .log
        .host()
        .unwrap()
        .status()
        .applied
        .index;
    wait(|| {
        replicas.iter().all(|replica| {
            replica
                .as_ref()
                .unwrap()
                .log
                .host()
                .unwrap()
                .status()
                .applied
                .index
                >= committed
        })
    });
    drop(servers[first].take());
    drop(replicas[first].take());
    drop(followers);
    wait(|| leader(&replicas).is_some());
    let mut resumed = sdk();
    resolve_gateway(|| grouped.put(target(), b"grouped", b"after failover"));
    resolve_gateway(|| grouped.end_session(false));
    assert_eq!(
        resolve_gateway(|| grouped.get(target(), b"grouped")),
        Some(b"after failover".to_vec())
    );
    assert_eq!(
        resolve_gateway(|| {
            let (_, _followers) = request_leader(&replicas)?;
            forwarded.get(target(), b"forwarded")
        })
        .as_deref(),
        Some(b"before failover".as_slice())
    );
    resolve_gateway(|| {
        let (_, _followers) = request_leader(&replicas)?;
        forwarded.put(target(), b"forwarded", b"after failover")
    });
    // Retry the original identity after losing its response/connection. A
    // newly elected gateway returns the old INSERT result without repeating it.
    assert!(resolve_gateway(|| resumed.insert(
        target(),
        b"receipt",
        b"original"
    )));
    // A matching row digest alone cannot acknowledge a different response.
    let (next, followers) = retry_aborted(|| request_leader(&replicas));
    assert_ne!(next, first);
    let journal = &replicas[next].as_ref().unwrap().store.journal;
    let saved = journal
        .entries()
        .unwrap()
        .into_iter()
        .find(|entry| {
            entry.participant.as_ref().is_some_and(|p| {
                p.outcome == Some(sto_core::protocol::journal::Outcome::Commit)
                    && p.receipt
                        .as_ref()
                        .is_some_and(|r| r.request.client == identity.id && r.request.sequence == 1)
            })
        })
        .unwrap();
    let participant = saved.participant.as_ref().unwrap();
    assert!(participant.rows.is_none() && participant.rows_digest.is_some());
    let mut receipt = participant.receipt.clone().unwrap();
    let retry = |receipt| sto_core::protocol::journal::Record::Prepare {
        transaction: saved.transaction.clone(),
        rows: vec![mako_runtime::redo::Row {
            table: 1,
            key: b"receipt".to_vec(),
            value: Some(b"original".to_vec()),
            commit_time: saved.transaction.commit_time,
        }],
        receipt,
    };
    assert_eq!(journal.apply(&retry(Some(receipt.clone()))).unwrap(), saved);
    receipt.response.value.push(7);
    for changed in [retry(None), retry(Some(receipt))] {
        assert_eq!(
            journal.apply(&changed).unwrap_err().code,
            ErrorCode::Conflict
        );
        assert!(sto_core::protocol::journal::acknowledge(&changed, &saved).is_err());
    }
    drop(followers);
    assert_eq!(
        resolve_gateway(|| resumed.get(target(), b"receipt")).as_deref(),
        Some(b"new value".as_slice())
    );
    on_elected(&replicas, |_, _| {
        coordinator.run(local.clone(), &mut worker, |tx| {
            assert_eq!(
                tx.get(&target(), b"remote")?.as_deref(),
                Some(b"first leader".as_slice())
            );
            tx.mutate(&target(), Mutation::Put, b"remote", b"next leader")?;
            tx.mutate(&local_target, Mutation::Put, b"local", b"next leader")?;
            Ok(())
        })
    });
    let mut wrong = group.clone();
    wrong.group = 38;
    assert!(network
        .find_leader(0, &wrong, Duration::from_secs(1))
        .is_err());
    drop(worker);
    drop(proxy);
    local.shutdown();
    local_log.shutdown();
    drop(servers);
}

#[test]
fn elected_replica_restores_prepared_intent_and_obeys_the_saved_decision() {
    use mako_runtime::receiver::RunningShard;
    use sto_core::protocol::journal::{self, Member, Outcome, Record, Transaction, TransactionId};

    for saved in [Some(Outcome::Commit), None] {
        let root = tempfile::tempdir().unwrap();
        let peers = peers(3);
        let mut replicas: Vec<_> = (1..=3)
            .map(|id| {
                Some(Replica::start(
                    &root.path().join(format!("rows-{id}")),
                    config(root.path(), id, &peers, true),
                ))
            })
            .collect();
        let network = Arc::new(Network::default());
        let mut servers: Vec<_> = replicas
            .iter()
            .map(|replica| {
                Some(
                    RunningShard::start(
                        replica.as_ref().unwrap().store.clone(),
                        network.clone(),
                        &mako_test_ports::address(),
                        1,
                        1,
                        16,
                    )
                    .unwrap(),
                )
            })
            .collect();
        // Staging, locking and saving the intent are one crash fixture.
        // Until Prepare, the stream and its locks live on one worker.
        let (first, followers) = retry_aborted(|| request_leader(&replicas));
        let endpoint = servers[first].as_ref().unwrap().address();
        let session = replicas[first]
            .as_ref()
            .unwrap()
            .store
            .log
            .sessions()
            .unwrap()
            .open(sto_core::protocol::sessions::Kind::Client)
            .unwrap();
        let id = TransactionId {
            coordinator: 0,
            worker: 0,
            incarnation: session.id,
            attempt: 1,
            token: session.token,
        };
        let authority = replicas[first].as_ref().unwrap().store.log.admit().unwrap();
        let ticket = replicas[first]
            .as_ref()
            .unwrap()
            .store
            .log
            .sessions()
            .unwrap()
            .reserve(
                id,
                0,
                sto_core::protocol::sessions::Kind::Client,
                authority.authority().unwrap(),
            )
            .unwrap();
        let Reply::OpenStream(Ok(lease)) = network
            .call(
                endpoint,
                Message::OpenNumberedStream { id, run: 1 },
                Duration::from_secs(5),
            )
            .unwrap()
        else {
            panic!("lease");
        };
        let Reply::Participant(response) = network
            .call(
                endpoint,
                Message::Participant(Request {
                    stream: Stream { node: 0, worker: 0 },
                    identity: Identity {
                        incarnation: lease,
                        attempt: 1,
                        sequence: 1,
                        term: 0,
                    },
                    action: Action::Stage {
                        writes: vec![Write {
                            access: target().access,
                            mutation: Mutation::Put,
                            key: b"in-doubt".to_vec(),
                            value: b"prepared data".to_vec(),
                        }],
                    },
                }),
                Duration::from_secs(5),
            )
            .unwrap()
        else {
            panic!("stage");
        };
        response.result.unwrap();
        let control = |endpoint: &str, action| {
            let reply = network
                .call(
                    endpoint,
                    Message::Transaction(TransactionRequest {
                        id,
                        lease,
                        term: 0,
                        action,
                    }),
                    Duration::from_secs(5),
                )
                .unwrap();
            match reply {
                Reply::Transaction(response) => response.result,
                Reply::Error(error) => Err(error),
                other => panic!("control: {other:?}"),
            }
        };
        let TransactionValue::Locked {
            timestamp,
            durable: true,
        } = control(endpoint, TransactionAction::Lock).unwrap()
        else {
            panic!("lock");
        };
        let transaction = Transaction {
            version: journal::VERSION,
            id,
            commit_time: CommitTime::new(timestamp, DistributedTerm::new(0).unwrap()),
            durable: true,
            members: vec![Member {
                owner: 0,
                lease,
                endpoints: servers
                    .iter()
                    .map(|server| server.as_ref().unwrap().address().to_owned())
                    .collect(),
            }],
        };
        let original = replicas[first].as_ref().unwrap();
        original
            .store
            .journal
            .apply(&Record::Begin(transaction.clone()))
            .unwrap();
        assert_eq!(
            control(endpoint, TransactionAction::Prepare(transaction.clone())).unwrap(),
            TransactionValue::Prepared
        );
        let live = original.store.journal.lookup(id).unwrap().unwrap();
        let participant = live.participant.unwrap();
        assert!(participant.rows_digest.is_none());
        let retry = Record::Prepare {
            transaction: transaction.clone(),
            rows: participant.rows.unwrap(),
            receipt: participant.receipt,
        };
        if let Some(outcome) = saved {
            original
                .store
                .journal
                .apply(&Record::Decide {
                    transaction: transaction.clone(),
                    outcome,
                })
                .unwrap();
        }
        drop((ticket, authority));
        let checkpoint = original.log.host().unwrap().checkpoint().unwrap();
        wait(|| {
            replicas.iter().all(|replica| {
                replica
                    .as_ref()
                    .unwrap()
                    .log
                    .host()
                    .unwrap()
                    .status()
                    .applied
                    .index
                    >= checkpoint.index
            })
        });
        drop(servers[first].take());
        drop(replicas[first].take());
        drop(followers);
        // No request has restored the saved locks here yet. A caller that uses
        // the journal directly gets the engine locks, but no vote.
        let second_vote = |store: &Store| -> Result<()> {
            let mut worker = store.database.worker().unwrap();
            let table = store.table(target().access.table).unwrap();
            let mut participant = worker.begin_participant(0).unwrap();
            assert!(participant
                .mutate(
                    &table.tree,
                    table.log_id,
                    mako_storage_api::Mutation::Put,
                    b"in-doubt",
                    b"second",
                    false,
                )
                .unwrap());
            participant.lock().unwrap();
            participant.validate().unwrap();
            let mut second = transaction.clone();
            // Another shard coordinates it, so this one needs no Begin.
            // Multi-shard transactions use their own unnumbered stream.
            second.id.coordinator = 1;
            second.id.incarnation = 23;
            second.id.token = Default::default();
            second.members.push(Member {
                owner: 1,
                lease: 1,
                endpoints: vec!["127.0.0.1:1".to_owned()],
            });
            second.commit_time = CommitTime::new(
                transaction
                    .commit_time
                    .timestamp()
                    .checked_successor(1)
                    .unwrap(),
                DistributedTerm::new(0).unwrap(),
            );
            let rows = participant
                .prepared_rows_for(second.id, second.commit_time)
                .unwrap();
            let result = store.journal.apply(&Record::Prepare {
                transaction: second.clone(),
                rows,
                receipt: None,
            });
            participant.finish(false).unwrap();
            let error = result.unwrap_err();
            if error.code == ErrorCode::RouteChanged {
                return Err(error);
            }
            assert_eq!(error.code, ErrorCode::Conflict, "{error}");
            assert!(store.journal.lookup(second.id)?.is_none());
            assert!(store.journal.lookup(id)?.unwrap().unresolved());
            Ok(())
        };
        on_elected(&replicas, |_, r| second_vote(&r.store));
        let outcome = saved.unwrap_or(Outcome::Abort);
        assert_eq!(
            on_elected(&replicas, |i, _| control(
                servers[i].as_ref().unwrap().address(),
                TransactionAction::Decide {
                    transaction: transaction.clone(),
                    outcome,
                }
            )),
            TransactionValue::Completed(outcome)
        );
        let lookup = || on_elected(&replicas, |_, r| r.store.journal.lookup(id)).unwrap();
        assert_eq!(lookup().decision, Some(outcome));
        assert_eq!(
            on_elected(&replicas, |_, r| r.try_read(b"in-doubt")).as_deref(),
            if saved.is_some() {
                Some(b"prepared data".as_slice())
            } else {
                None
            }
        );
        let finished = lookup();
        let participant = finished.participant.as_ref().unwrap();
        assert_eq!(participant.outcome, Some(outcome));
        assert!(participant.rows.is_none() && participant.rows_digest.is_some());
        on_elected(&replicas, |_, r| {
            match r.store.journal.apply(&retry) {
                Err(e) if e.code == ErrorCode::RouteChanged => return Err(e),
                result if outcome == Outcome::Commit => assert_eq!(result.unwrap(), finished),
                result => assert_eq!(result.unwrap_err().code, ErrorCode::Conflict),
            }
            Ok(())
        });
        let complete = Record::Complete { transaction, outcome };
        assert_eq!(
            on_elected(&replicas, |_, r| r.store.journal.apply(&complete)),
            finished
        );
    }
}
