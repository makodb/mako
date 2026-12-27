//! Recovery checkpoints use the existing participant control service. No SQL
//! transaction is created, committed, replayed, or resolved by this operation.
use super::*;

/// A durable local recovery cut, not an atomic cluster snapshot or SQLite page count.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ShardCheckpoint {
    pub owner: u32,
    pub index: u64,
    pub term: u64,
}

impl Client {
    /// Checkpoint every participant in the captured topology. The control
    /// service runs the existing local/Raft checkpoint path on each authority.
    /// A failure may follow completed maintenance on earlier shards; neither
    /// failure nor success changes the outcome of any caller transaction.
    pub fn checkpoint(&self, store: Arc<Store>) -> Result<Vec<ShardCheckpoint>> {
        if store.owner != self.stream.node {
            return Err(Error::new(
                ErrorCode::Invalid,
                "checkpoint coordinator belongs to another shard",
            ));
        }
        let started = Instant::now();
        let protection = store.protect_coordinator()?;
        let registry = store
            .membership
            .get()
            .map(|membership| membership.snapshot());
        let mut endpoints = registry.as_ref().map_or_else(
            || (*self.endpoints).clone(),
            |registry| {
                registry
                    .members()
                    .into_iter()
                    .map(|owner| (owner, registry.shards[&owner].endpoint.clone()))
                    .collect()
            },
        );
        let replicas = registry
            .as_ref()
            .map_or_else(|| self.replicas.clone(), |registry| registry.replicas());
        // Static configurations may specify an owner only through its replica
        // group. Managed configurations use the captured participating set.
        if registry.is_none() {
            for (&owner, group) in &replicas {
                let address = group.endpoints.first().ok_or_else(|| {
                    Error::new(ErrorCode::Invalid, "checkpoint replica group is empty")
                })?;
                endpoints.entry(owner).or_insert_with(|| address.clone());
            }
        }
        let service = crate::receiver::ParticipantService::for_store(&store, self.network.clone())?;
        endpoints.insert(store.owner, service.endpoint(&store)?);
        let remaining = || {
            let time = self.timeout.saturating_sub(started.elapsed());
            if time.is_zero() {
                Err(Error::new(
                    ErrorCode::Transport,
                    "checkpoint deadline elapsed",
                ))
            } else {
                Ok(time)
            }
        };
        #[cfg(feature = "test-hooks")]
        checkpoint_pause::after_capture(
            store.owner,
            registry.as_ref().map(|registry| registry.version),
            endpoints.keys().copied().collect(),
        );
        let mut cuts = Vec::with_capacity(endpoints.len());
        for (owner, configured) in endpoints {
            let cut = (|| {
                protection.check()?;
                let endpoint = match replicas.get(&owner) {
                    Some(group) => self.network.find_leader(owner, group, remaining()?)?,
                    None => configured,
                };
                // Pin this request to the discovered endpoint. Do not hide a
                // lost response by resending to a different authority.
                match self
                    .network
                    .call(&endpoint, Message::Checkpoint { owner }, remaining()?)?
                {
                    Reply::Checkpoint {
                        owner: actual,
                        position,
                    } if actual == owner => {
                        let (index, term) = position?;
                        Ok(ShardCheckpoint { owner, index, term })
                    }
                    Reply::Error(error) => Err(error),
                    _ => Err(Error::new(
                        ErrorCode::Transport,
                        "unexpected checkpoint reply",
                    )),
                }
            })()
            .map_err(|error: Error| {
                Error::new(
                    error.code,
                    format!(
                        "checkpoint shard {owner} after {} completed cuts: {}",
                        cuts.len(),
                        error.message
                    ),
                )
            })?;
            cuts.push(cut);
        }
        protection.check()?;
        if let (Some(membership), Some(captured)) = (store.membership.get(), registry) {
            if membership.snapshot().version != captured.version {
                return Err(Error::new(
                    ErrorCode::RouteChanged,
                    "checkpoint topology changed after partial maintenance",
                ));
            }
        }
        Ok(cuts)
    }
}
