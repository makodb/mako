//! Remote participant identity and delivery, independent of SRPC and storage.
use crate::protocol::{
    contracts::{CommitLog, Transport},
    wire::*,
};
use std::{collections::BTreeMap, sync::Arc, time::Duration};

struct Peer {
    incarnation: u64,
    sequence: u64,
    endpoint: String,
}
pub struct Remotes {
    cleanup_failure: Option<Error>,
    network: Arc<dyn Transport>,
    endpoints: Arc<BTreeMap<u32, String>>,
    replicas: BTreeMap<u32, ReplicaSet>,
    stream: Stream,
    identity: Identity,
    token: crate::protocol::sessions::Token,
    /// Distinguishes the runs of one numbered transaction at its participants.
    run: u64,
    peers: BTreeMap<u32, Peer>,
    targets: BTreeMap<(u32, u16, Vec<u8>), Access>,
    log: Arc<dyn CommitLog>,
    timeout: Duration,
}
impl Remotes {
    pub fn transaction_id(&self) -> crate::protocol::journal::TransactionId {
        crate::protocol::journal::TransactionId {
            coordinator: self.stream.node,
            worker: self.stream.worker,
            incarnation: self.identity.incarnation,
            attempt: self.identity.attempt,
            token: self.token,
        }
    }
    pub fn owners(&self) -> Vec<u32> {
        self.peers.keys().copied().collect()
    }
    pub fn members(&self) -> Vec<crate::protocol::journal::Member> {
        self.peers
            .iter()
            .map(|(&owner, peer)| {
                let mut endpoints = vec![peer.endpoint.clone()];
                if let Some(replicas) = self.replicas.get(&owner) {
                    for endpoint in &replicas.endpoints {
                        if !endpoints.contains(endpoint) {
                            endpoints.push(endpoint.clone());
                        }
                    }
                }
                crate::protocol::journal::Member {
                    owner,
                    endpoints,
                    lease: peer.incarnation,
                }
            })
            .collect()
    }
    pub fn transaction_call(
        &self,
        owner: u32,
        action: TransactionAction,
    ) -> Result<TransactionValue> {
        let peer = self.peers.get(&owner).ok_or_else(|| {
            Error::new(
                ErrorCode::Invalid,
                "transaction participant is not enrolled",
            )
        })?;
        let id = self.transaction_id();
        let reply = self.network.call(
            &peer.endpoint,
            Message::Transaction(TransactionRequest {
                id,
                lease: peer.incarnation,
                term: self.identity.term,
                action,
            }),
            self.timeout,
        )?;
        match reply {
            Reply::Transaction(response) if response.id == id && response.owner == owner => {
                response.result
            }
            Reply::Error(error) => Err(error),
            _ => Err(Error::new(
                ErrorCode::Transport,
                "transaction reply identity mismatch",
            )),
        }
    }

    fn select(&mut self, owner: u32) -> Result<()> {
        if !self.peers.contains_key(&owner) {
            let endpoint = if let Some(replicas) = self.replicas.get(&owner) {
                self.network.find_leader(owner, replicas, self.timeout)?
            } else {
                self.endpoints
                    .get(&owner)
                    .cloned()
                    .ok_or_else(|| Error::new(ErrorCode::Invalid, "missing shard endpoint"))?
            };
            let claim = if self.log.sessions().is_some()
                && crate::protocol::sessions::numbered(self.identity.incarnation)
            {
                Message::OpenNumberedStream {
                    id: self.transaction_id(),
                    run: self.run,
                }
            } else {
                Message::OpenStream {
                    stream: self.stream,
                    nonce: self.identity.incarnation,
                }
            };
            let incarnation = match self.network.call(&endpoint, claim, self.timeout)? {
                Reply::OpenStream(result) => result?,
                Reply::Error(error) => return Err(error),
                _ => {
                    return Err(Error::new(
                        ErrorCode::Transport,
                        "invalid stream claim reply",
                    ))
                }
            };
            self.peers.insert(
                owner,
                Peer {
                    incarnation,
                    sequence: 0,
                    endpoint,
                },
            );
        }
        Ok(())
    }
    pub fn call(&mut self, owner: u32, action: Action) -> Result<Value> {
        self.select(owner)?;
        // A lost initial reply may leave a remote session requiring ABORT.
        let peer = self
            .peers
            .get_mut(&owner)
            .expect("selected participant endpoint");
        peer.sequence = peer.sequence.checked_add(1).ok_or_else(|| {
            Error::new(
                ErrorCode::Capacity,
                "participant request sequence exhausted",
            )
        })?;
        let identity = Identity {
            incarnation: peer.incarnation,
            sequence: peer.sequence,
            ..self.identity
        };
        let reply = self.network.call(
            &peer.endpoint,
            Message::Participant(Request {
                stream: self.stream,
                identity,
                action,
            }),
            self.timeout,
        )?;
        match reply {
            Reply::Participant(response) if response.identity == identity => response.result,
            Reply::Error(error) => Err(error),
            _ => Err(Error::new(
                ErrorCode::Transport,
                "reply does not match pending participant identity",
            )),
        }
    }
    fn all(&mut self, action: Action) -> Result<()> {
        let owners: Vec<_> = self.peers.keys().copied().collect();
        let mut failure = None;
        for owner in owners {
            // Send cleanup to every peer even when an earlier ABORT failed.
            if let Err(error) = self.call(owner, action.clone()) {
                failure.get_or_insert(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }
}
/// The lanes of a numbered transaction live in its coordinator's process, so
/// distinct values within one process are enough.
fn next_run() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
impl Remotes {
    pub fn new(
        network: Arc<dyn Transport>,
        endpoints: Arc<BTreeMap<u32, String>>,
        replicas: BTreeMap<u32, ReplicaSet>,
        stream: Stream,
        identity: Identity,
        log: Arc<dyn CommitLog>,
        timeout: Duration,
    ) -> Self {
        Self {
            network,
            endpoints,
            replicas,
            stream,
            identity,
            token: Default::default(),
            run: next_run(),
            log,
            timeout,
            peers: BTreeMap::new(),
            targets: BTreeMap::new(),
            cleanup_failure: None,
        }
    }
    /// Name the database session of a numbered transaction.
    pub fn with_token(mut self, token: crate::protocol::sessions::Token) -> Self {
        self.token = token;
        self
    }
    pub fn identity(&self) -> Identity {
        self.identity
    }
    pub fn remote_identity(&mut self, owner: u32) -> Result<Identity> {
        self.select(owner)?;
        Ok(Identity {
            incarnation: self.peers[&owner].incarnation,
            ..self.identity
        })
    }
    /// Pin a historical read at the very same leader selected for the
    /// participant stream, even if discovery changes during the attempt.
    pub fn snapshot_peer(&mut self, owner: u32) -> Result<(&str, &Arc<dyn Transport>, Duration)> {
        self.select(owner)?;
        Ok((&self.peers[&owner].endpoint, &self.network, self.timeout))
    }
    pub fn take_cleanup_failure(&mut self) -> Option<Error> {
        self.cleanup_failure.take()
    }
    pub fn bind_target(&mut self, target: &Target, key: &[u8]) -> Result<()> {
        if self.targets.iter().any(|((owner, id, _), access)| {
            *owner == target.owner && *id == target.log_id && access.table != target.access.table
        }) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "remote log ID identifies two physical tables",
            ));
        }
        let slot = self
            .targets
            .entry((target.owner, target.log_id, key.to_vec()))
            .or_insert_with(|| target.access.clone());
        if slot != &target.access {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "remote table route changed during transaction",
            ));
        }
        Ok(())
    }
}

impl Remotes {
    pub fn stage(
        &mut self,
        shard: u32,
        table: u16,
        mutation: Mutation,
        key: &[u8],
        value: &[u8],
    ) -> Result<()> {
        let access = self
            .targets
            .get(&(shard, table, key.to_vec()))
            .cloned()
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "remote table was not resolved"))?;
        self.call(
            shard,
            Action::Stage {
                writes: vec![Write {
                    access,
                    mutation,
                    key: key.to_vec(),
                    value: value.to_vec(),
                }],
            },
        )
        .map(|_| ())
    }
    pub fn timestamp(&mut self) -> Result<MakoTimestamp> {
        let mut maximum = MakoTimestamp::ZERO;
        for owner in self.peers.keys().copied().collect::<Vec<_>>() {
            match self.call(owner, Action::Timestamp)? {
                Value::Timestamp(timestamp) => maximum = maximum.max(timestamp),
                _ => {
                    return Err(Error::new(
                        ErrorCode::Transport,
                        "missing participant timestamp",
                    ))
                }
            }
        }
        Ok(maximum)
    }
    pub fn validate(&mut self) -> Result<()> {
        self.all(Action::Validate)
    }
    pub fn install(&mut self, timestamp: MakoTimestamp) -> Result<()> {
        self.all(Action::Install { timestamp })
    }
    pub fn abort(&mut self) -> Result<()> {
        self.all(Action::Abort).map_err(|error| {
            let error = Error::new(
                ErrorCode::Unknown,
                format!("remote cleanup was not confirmed: {error}"),
            );
            self.cleanup_failure = Some(error.clone());
            error
        })
    }
    pub fn log(&mut self, bytes: &[u8], commit_time: CommitTime) -> Result<()> {
        self.log.append(bytes, commit_time)
    }
}

use crate::clock::distributed::CommitTime;

use crate::clock::MakoTimestamp;
