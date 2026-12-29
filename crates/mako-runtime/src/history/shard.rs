//! A logical snapshot can outlive any one participant attempt. Claim the
//! selected leader once, and retain that exact registration across attempts.
use super::*;
use crate::wire::{Message, Reply};
use sto_core::protocol::{contracts::Transport, remote::Remotes};

pub(super) struct Peers {
    started: Instant,
    pins: Mutex<BTreeMap<u32, Peer>>,
}

struct Peer {
    owner: u32,
    timestamp: MakoTimestamp,
    endpoint: String,
    network: Arc<dyn Transport>,
    timeout: Duration,
    pin: ShardPin,
}

fn expired() -> Error {
    Error::new(ErrorCode::SnapshotTooOld, "shard snapshot expired")
}

fn request(
    network: &dyn Transport,
    endpoint: &str,
    timeout: Duration,
    owner: u32,
    timestamp: MakoTimestamp,
    action: PinAction,
) -> Result<(ShardPin, Duration)> {
    match network.call(
        endpoint,
        Message::SnapshotPin {
            owner,
            timestamp,
            action,
        },
        timeout,
    )? {
        Reply::SnapshotPin {
            owner: shard,
            timestamp: at,
            pin,
        } if shard == owner && at == timestamp => pin,
        Reply::Error(error) => Err(error),
        _ => Err(Error::new(
            ErrorCode::Transport,
            "snapshot reply identity mismatch",
        )),
    }
}

impl Peer {
    fn send(&self, action: PinAction) -> Result<Duration> {
        let (pin, limit) = request(
            &*self.network,
            &self.endpoint,
            self.timeout,
            self.owner,
            self.timestamp,
            action,
        )?;
        if pin != self.pin {
            return Err(expired());
        }
        Ok(limit)
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        // A lost reply (or loss of the entire coordinator) cannot leave
        // a permanent pin. Every shard enforces its own maximum age.
        let _ = self.send(PinAction::Release(self.pin));
    }
}

impl Peers {
    pub(super) fn new(started: Instant) -> Self {
        Self {
            started,
            pins: Mutex::default(),
        }
    }

    pub(super) fn check(&self) -> Result<Duration> {
        let mut limit = Duration::MAX;
        for peer in self.pins.lock().values() {
            limit = limit.min(peer.send(PinAction::Check(peer.pin))?);
        }
        Ok(limit)
    }
}

impl SnapshotLease {
    /// A shard knows the age sent at first contact and the time since
    /// arrival. Only the coordinator can also count the transit interval.
    pub(super) fn check_remote_age(&self, peers: &Peers, limit: Duration) -> Result<()> {
        if peers.started.elapsed() >= limit {
            // Raising the remote age later cannot revive this read.
            self.registry.0.lock().pins.remove(&self.id);
            return Err(expired());
        }
        Ok(())
    }

    /// A paged iterator may return before it reaches the last segment.
    /// Check every grant before exposing even its first buffered row.
    pub(crate) fn preflight_scan(
        &self,
        remotes: &mut Remotes,
        segments: &[crate::storage::ScanSegment],
    ) -> Result<()> {
        let Some(peers) = &self.shards else {
            return Ok(());
        };
        let mut checked = std::collections::BTreeSet::new();
        for segment in segments {
            let owner = segment.route.owner;
            let generation = segment.route.ownership_version;
            if !checked.insert((owner, generation)) {
                continue;
            }
            if owner == self.owner {
                self.registry
                    .0
                    .lock()
                    .check_grant(generation, self.timestamp)?;
            } else {
                self.touch(remotes, owner)?;
                if generation != 0 {
                    let pins = peers.pins.lock();
                    let peer = &pins[&owner];
                    let limit = peer.send(PinAction::CheckGrant {
                        pin: peer.pin,
                        generation,
                    })?;
                    self.check_remote_age(peers, limit)?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn touch(&self, remotes: &mut Remotes, owner: u32) -> Result<()> {
        let Some(peers) = &self.shards else {
            return Ok(());
        };
        if owner == self.owner {
            return Ok(());
        }
        let (endpoint, network, timeout) = remotes.snapshot_peer(owner)?;
        // Cloned ReadOptions can touch this shard concurrently. Serialize
        // first use on the lease, never under the shard's registry or gate.
        let mut pins = peers.pins.lock();
        if let Some(peer) = pins.get(&owner) {
            if peer.endpoint != endpoint {
                return Err(expired());
            }
            return Ok(());
        }
        let (pin, limit) = request(
            &**network,
            endpoint,
            timeout,
            owner,
            self.timestamp,
            PinAction::Acquire {
                age: peers.started.elapsed(),
            },
        )?;
        let peer = Peer {
            owner,
            timestamp: self.timestamp,
            endpoint: endpoint.to_owned(),
            network: network.clone(),
            timeout,
            pin,
        };
        self.check_remote_age(peers, limit)?;
        pins.insert(owner, peer);
        Ok(())
    }
}

impl Book {
    fn verify_remote(&self, at: MakoTimestamp, pin: ShardPin) -> Result<()> {
        if !self
            .pins
            .get(&pin.id)
            .is_some_and(|p| p.time == at && p.remote == Some(pin.lease))
        {
            return Err(expired());
        }
        Ok(())
    }
}

impl Store {
    pub(crate) fn remote_snapshot(
        &self,
        owner: u32,
        at: MakoTimestamp,
        action: PinAction,
    ) -> Result<(ShardPin, Duration)> {
        if owner != self.owner || !at.is_valid() || at.checked_successor(1).is_none() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "invalid snapshot registration",
            ));
        }
        {
            let mut book = self.history.0.lock();
            if !book.sharded() {
                return Err(Error::new(ErrorCode::Invalid, "expected a logged shard"));
            }
            if let PinAction::Release(pin) = action {
                book.verify_remote(at, pin)?;
                book.pins.remove(&pin.id);
                return Ok((pin, book.max_age()));
            }
            // Report history loss even when this replica cannot serve reads.
            book.check_time(at)?;
        }
        let protection = self.protect()?;
        let pin = match action {
            PinAction::Acquire { age } => {
                let started = Instant::now().checked_sub(age).ok_or_else(expired)?;
                if age >= self.history.0.lock().max_age() {
                    return Err(expired());
                }
                let lease = crate::receiver::fresh_lease()?;
                protection.close_history(at)?;
                let id = self.history.0.lock().register(Pin {
                    time: at,
                    term: protection.authority(),
                    started,
                    remote: Some(lease),
                })?;
                ShardPin { id, lease }
            }
            PinAction::Check(pin) | PinAction::CheckGrant { pin, .. } => pin,
            PinAction::Release(_) => unreachable!(),
        };
        protection.check()?;
        let mut book = self.history.0.lock();
        book.verify_remote(at, pin)?;
        if book.active_term(pin.id, at)? != protection.authority() {
            book.pins.remove(&pin.id);
            return Err(expired());
        }
        if let PinAction::CheckGrant { generation, .. } = action {
            book.check_grant(generation, at)?;
        }
        Ok((pin, book.max_age()))
    }
}

#[cfg(all(test, feature = "rocksdb-engine"))]
#[test]
fn a_slow_first_registration_counts_against_the_remote_age_limit() {
    use crate::node::RunningNode;
    let dir = tempfile::tempdir().unwrap();
    let node = |owner: u32| {
        let root = dir.path().join(owner.to_string());
        let cfg = serde_json::from_value(serde_json::json!({
            "engine":{"kind":"rocksdb","directory":root.join("data")},
            "persistence":{"directory":root,"create":true,"sync_writes":true},
            "owner":owner,"nodes":2,"listen":"127.0.0.1:0",
            "tables":[{"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0}]
        }))
        .unwrap();
        RunningNode::start(cfg).unwrap()
    };
    let (a, b) = (node(0), node(1));
    let limit = |seconds| {
        b.store
            .log
            .history(Some(HistoryOptions {
                max_snapshot_age_seconds: Some(seconds),
                window: Some(HistoryWindow::KeepAll),
            }))
            .unwrap()
    };
    limit(30);
    let mut lease = a.store.read_snapshot().unwrap();
    let timestamp = lease.timestamp;
    let endpoint = b.address().to_owned();
    let timeout = Duration::from_secs(120);
    let (pin, age_limit) = request(
        &*a.network,
        &endpoint,
        timeout,
        1,
        timestamp,
        PinAction::Acquire {
            age: Duration::ZERO,
        },
    )
    .unwrap();
    assert_eq!(age_limit, Duration::from_secs(30));
    // The age was zero at send. Model a minute in transit without a
    // wall-clock sleep. The remote registration itself is still fresh.
    let start = Instant::now() - Duration::from_secs(60);
    let token = Arc::get_mut(&mut lease).unwrap();
    token
        .registry
        .0
        .lock()
        .pins
        .get_mut(&token.id)
        .unwrap()
        .started = start;
    let peers = token.shards.as_mut().unwrap();
    peers.started = start;
    peers.pins.get_mut().insert(
        1,
        Peer {
            owner: 1,
            timestamp,
            endpoint,
            network: a.network.clone(),
            timeout,
            pin,
        },
    );
    assert_eq!(b.store.log.history(None).unwrap().open_snapshots, 1);
    assert_eq!(lease.check().unwrap_err().code, ErrorCode::SnapshotTooOld);
    limit(600);
    assert_eq!(lease.check().unwrap_err().code, ErrorCode::SnapshotTooOld);
    drop(lease);
    for node in [&a, &b] {
        assert_eq!(node.store.log.history(None).unwrap().open_snapshots, 0);
    }
}

#[cfg(all(
    test,
    feature = "logging",
    feature = "rocksdb-engine",
    any(feature = "test-hooks", feature = "adoption-test-hooks")
))]
#[test]
fn a_partitioned_coordinator_cannot_release_a_buffered_sharded_read() {
    use crate::{
        client::Client,
        node::{ReplicaPeer, RunningNode},
        storage::CommitPermit,
        wire,
    };
    use std::{
        net::TcpListener,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Once,
        },
        thread,
    };
    use sto_core::{
        clock::distributed::CommitTime,
        protocol::journal::{Entry, Journal, Record, TransactionId},
    };

    // Count actual admissions through this lease, independently of ordinary
    // transaction and participant admission, elections and background work.
    struct LeaseLog {
        log: Arc<dyn CommitLog>,
        confirmations: AtomicUsize,
    }
    impl Journal for LeaseLog {
        fn durable(&self) -> bool {
            self.log.durable()
        }
        fn apply(&self, record: &Record) -> Result<Entry> {
            self.log.apply(record)
        }
        fn lookup(&self, id: TransactionId) -> Result<Option<Entry>> {
            self.log.lookup(id)
        }
        fn entries(&self) -> Result<Vec<Entry>> {
            self.log.entries()
        }
    }
    impl CommitLog for LeaseLog {
        fn replica_status(&self, owner: u32) -> wire::ReplicaStatus {
            self.log.replica_status(owner)
        }
        fn admit(&self) -> Result<Box<dyn CommitPermit>> {
            self.confirmations.fetch_add(1, Ordering::Relaxed);
            self.log.admit()
        }
        fn append(&self, bytes: &[u8], time: CommitTime) -> Result<()> {
            self.log.append(bytes, time)
        }
    }

    const WAIT: Duration = Duration::from_secs(30);
    const EXTRA_ROWS: usize = 2 * mako_sharding::full_scan_core::PAGE_ROWS;
    let dir = tempfile::tempdir().unwrap();
    let shard = |owner: u32| {
        let sockets: Vec<_> = (20_000..32_000)
            .filter_map(|port| TcpListener::bind(("127.0.0.1", port)).ok())
            .take(6)
            .collect();
        assert_eq!(sockets.len(), 6);
        let peers: Vec<_> = sockets
            .chunks_exact(2)
            .enumerate()
            .map(|(i, pair)| ReplicaPeer {
                id: i as u16 + 1,
                address: pair[0].local_addr().unwrap().to_string(),
                endpoint: pair[1].local_addr().unwrap().to_string(),
            })
            .collect();
        drop(sockets);
        [0, 1, 2].map(|i| {
            let local = &peers[i];
            let root = dir.path().join(format!("{owner}-{i}"));
            RunningNode::start(serde_json::from_value(serde_json::json!({
                "owner":owner, "nodes":2, "listen":local.endpoint,
                "tables":[
                    {"id":1,"name":"rows","kind":"governed","warehouse":false,"initial_owner":0},
                    {"id":2,"name":"other","kind":"governed","warehouse":false,"initial_owner":1}
                ],
                "engine":{"kind":"rocksdb","directory":root.join("data"),"history":{"window":"keep_all"}},
                "replication":{"directory":root,"create":true,"group":8021+owner,"id":local.id,
                    "listen":local.address,"peers":peers}
            })).unwrap()).unwrap()
        })
    };
    fn leader(nodes: &[Arc<Store>; 3], after: u64) -> usize {
        let deadline = Instant::now() + WAIT;
        loop {
            for (i, store) in nodes.iter().enumerate() {
                let host = store.raft.get().unwrap();
                let status = host.status();
                assert!(status.failure.is_none(), "{status:?}");
                if status.is_leader
                    && status.term > after
                    && host
                        .read_barrier(status.term, Duration::from_millis(500))
                        .is_ok()
                {
                    return i;
                }
            }
            assert!(Instant::now() < deadline, "no quorum after term {after}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    // Delay the real remote pin check after the coordinator has buffered a
    // row. Partition Raft alone, leaving both participant services reachable.
    struct Partition {
        network: Arc<dyn Transport>,
        nodes: [Arc<Store>; 3],
        original: usize,
        switched: Once,
    }
    impl Transport for Partition {
        fn call(&self, endpoint: &str, message: Message, timeout: Duration) -> Result<Reply> {
            if let Message::SnapshotPin {
                timestamp,
                action: PinAction::Check(_),
                ..
            } = &message
            {
                self.switched.call_once(|| {
                    let old = self.nodes[self.original].raft.get().unwrap();
                    let term = old.leader_term().unwrap();
                    old.set_isolated(true);
                    let next = &self.nodes[leader(&self.nodes, term)];
                    next.log.history(Some(HistoryOptions {
                        window: Some(HistoryWindow::Seconds(0)),
                        ..Default::default()
                    })).unwrap();
                    let deadline = Instant::now() + WAIT;
                    while next.log.history(None).unwrap().cutoff <= *timestamp {
                        assert!(Instant::now() < deadline, "new leader did not advance the cutoff");
                        thread::sleep(Duration::from_millis(20));
                    }
                    let status = next.raft.get().unwrap().status();
                    assert!(status.term > term);
                    assert!(status.applied.index > old.status().applied.index);
                    assert_eq!(old.leader_term(), Some(term));
                    eprintln!("old term {term}, applied {:?}, successor applied {:?}, read {timestamp:?}, cutoff {:?}",
                        old.status().applied, status.applied, next.log.history(None).unwrap().cutoff);
                });
                let reply = self.network.call(endpoint, message, timeout)?;
                assert!(
                    matches!(&reply, Reply::SnapshotPin { pin: Ok(_), .. }),
                    "{reply:?}"
                );
                return Ok(reply);
            }
            self.network.call(endpoint, message, timeout)
        }
    }

    let [local, remote] = [0, 1].map(shard);
    let stores = local.each_ref().map(|n| n.store.clone());
    let original = leader(&stores, 0);
    let a = &local[original];
    let b = &remote[leader(&remote.each_ref().map(|n| n.store.clone()), 0)];
    let mut client = Client::new(
        a.network.clone(),
        BTreeMap::from([(1, b.address().to_owned())]),
        wire::Stream { node: 0, worker: 0 },
        0,
        WAIT,
    )
    .unwrap();
    let mut worker = a.store.database.worker().unwrap();
    let [here, there] = [1, 2].map(|table| wire::TableKey {
        table,
        warehouse: 0,
    });
    client
        .run(a.store.clone(), &mut worker, |tx| {
            for key in [here, there] {
                tx.mutate_routed(&a.schema, key, wire::Mutation::Put, b"k", b"before")?;
            }
            for i in 0..EXTRA_ROWS {
                tx.mutate_routed(
                    &a.schema,
                    there,
                    wire::Mutation::Put,
                    &i.to_be_bytes(),
                    b"before",
                )?;
            }
            Ok(())
        })
        .unwrap();
    let at = a.store.read_snapshot().unwrap().timestamp;
    client
        .run(a.store.clone(), &mut worker, |tx| {
            for key in [here, there] {
                tx.mutate_routed(&a.schema, key, wire::Mutation::Put, b"k", b"after")?;
            }
            Ok(())
        })
        .unwrap();
    let mut lease = a.store.read_snapshot_at(at).unwrap();
    let counted = Arc::new(LeaseLog {
        log: lease.log().unwrap(),
        confirmations: AtomicUsize::new(0),
    });
    let log: Arc<dyn CommitLog> = counted.clone();
    Arc::get_mut(&mut lease).unwrap().log = Arc::downgrade(&log);
    let confirmations = || counted.confirmations.load(Ordering::Relaxed);
    let mut tx = client
        .begin_snapshot(a.store.clone(), &mut worker, lease.clone())
        .unwrap();
    assert_eq!(confirmations(), 0, "binding a lease exposed no result");
    assert_eq!(
        tx.get_routed(&a.schema, there, b"k").unwrap().unwrap(),
        b"before"
    );
    assert_eq!(confirmations(), 1);
    assert_eq!(
        tx.get_routed(&a.schema, here, b"k").unwrap().unwrap(),
        b"before"
    );
    assert_eq!(confirmations(), 2);
    // Two full pages of binary keys, followed by the older version of k.
    let rows = tx
        .scan_routed(
            &a.schema,
            there,
            wire::Bound::Unbounded,
            wire::Bound::Unbounded,
            false,
            EXTRA_ROWS + 2,
        )
        .unwrap();
    assert_eq!(confirmations(), 3, "one confirmation for the whole scan");
    assert_eq!(rows.len(), EXTRA_ROWS + 1);
    for (i, row) in rows[..EXTRA_ROWS].iter().enumerate() {
        assert_eq!(row.key, i.to_be_bytes());
    }
    assert_eq!(rows[EXTRA_ROWS].key, b"k");
    for row in &rows {
        assert_eq!(row.value, b"before");
        assert!(row.commit_time.is_valid() && row.commit_time.timestamp() <= at);
    }
    tx.abort().unwrap();
    lease.check_registration().unwrap();
    assert_eq!(confirmations(), 3, "cleanup exposed no result");
    lease.check().unwrap();
    assert_eq!(confirmations(), 4, "revisiting buffered rows");
    let mut tx = client
        .begin_snapshot(a.store.clone(), &mut worker, lease.clone())
        .unwrap();
    assert_eq!(confirmations(), 4, "rebinding a lease exposed no result");
    for node in [a, b] {
        assert_eq!(
            node.store.log.history(None).unwrap().oldest_snapshot,
            Some(at)
        );
    }
    let partition = {
        let mut pins = lease.shards.as_ref().unwrap().pins.lock();
        let peer = pins.get_mut(&1).unwrap();
        let partition = Arc::new(Partition {
            network: peer.network.clone(),
            nodes: stores,
            original,
            switched: Once::new(),
        });
        peer.network = partition.clone();
        partition
    };
    let answer = tx.get_routed(&a.schema, here, b"k");
    assert!(partition.switched.is_completed());
    assert!(a.store.raft.get().unwrap().status().is_leader);
    tx.abort().unwrap();
    a.store.raft.get().unwrap().set_isolated(false);
    assert_eq!(answer.unwrap_err().code, ErrorCode::RouteChanged);
    assert_eq!(confirmations(), 5, "one refused confirmation");
    drop(lease);
    assert_eq!(b.store.log.history(None).unwrap().open_snapshots, 0);
}
