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
