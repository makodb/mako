//! Durable logical membership and serialized replica-change intents.
use super::*;
pub use mako_sharding::registry as core;
pub const REGISTRY: u32 = 203;
pub const CHANGE: u32 = 204;
pub const REPLICATION: u32 = 205;
#[cfg(feature = "logging")]
pub(super) const BIND_FOUNDER: u32 = 209;
/// Reserve space for nested wire versions, cluster identity and membership/RPC
/// envelopes. Never commit a registry that clients cannot subsequently read.
pub(crate) const MAX_REGISTRY_BYTES: u64 = crate::wire::MAX_CONTROL_BYTES as u64 - 1024;
// Fixed-width bincode map entry: key, request header, WithdrawPromotion,
// version, complete, phase and absent quorum. Checked against a real insert.
const WITHDRAWAL_BYTES: u64 = 16 + 24 + (4 + 4 + 16) + 8 + 1 + 4 + 1;

fn same_group(old: &Shard, new: &Shard) -> bool {
    match (&old.replicas, &new.replicas) {
        (None, None) => true,
        (Some(before), Some(after)) => {
            // A publication can skip the version that bound the single
            // founder. Its old label and assigned group ID stay pinned.
            let same = before.group == after.group && old.founder_label == new.founder_label;
            let first = old.founder_label.is_none()
                && before.endpoints.len() == 1
                && matches!(old.phase, core::JOINING | core::ACTIVE)
                && new.founder_label == Some(before.group)
                && after.group != 0;
            same || first
        }
        _ => false,
    }
}

fn same_group_expanded(old: &Shard, new: &Shard) -> bool {
    old.endpoint == new.endpoint
        && same_group(old, new)
        && old
            .replicas
            .as_ref()
            .zip(new.replicas.as_ref())
            .is_none_or(|(before, after)| after.endpoints.starts_with(&before.endpoints))
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shard {
    pub id: u32,
    pub endpoint: String,
    #[serde(default)]
    pub replicas: Option<ReplicaSet>,
    /// Original setting accepted on restart after a single voter published
    /// its journal ID. All clients use the assigned ID in replicas.group.
    #[serde(default)]
    pub founder_label: Option<u64>,
    pub phase: u8,
}

impl Shard {
    #[cfg(feature = "logging")]
    fn bind_founder(&mut self, endpoint: &str, label: u64, group: u64) -> Result<bool> {
        let replicas = self
            .replicas
            .as_mut()
            .ok_or_else(|| invalid("missing replica group"))?;
        if self.endpoint != crate::rpc::advertised(endpoint)? || group == 0 {
            return Err(invalid("founder differs from registered shard"));
        }
        if self.founder_label == Some(label) && replicas.group == group {
            return Ok(false);
        }
        if self.founder_label.is_some()
            || replicas.group != label
            || replicas.endpoints.len() != 1
            || !matches!(self.phase, core::JOINING | core::ACTIVE)
        {
            return Err(invalid("cannot replace a registered group ID"));
        }
        self.founder_label = Some(label);
        replicas.group = group;
        Ok(true)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Action {
    Add {
        id: u32,
        endpoint: String,
        replicas: Option<ReplicaSet>,
    },
    Activate(u32),
    Drain(u32),
    Remove(u32),
    Replica {
        id: u32,
        expected_index: u64,
        change: crate::replication::ReplicaChange,
    },
    WithdrawPromotion {
        id: u32,
        client: u64,
        sequence: u64,
    },
}
impl Action {
    pub(crate) fn normalize(&mut self) -> Result<()> {
        match self {
            Self::Add {
                endpoint, replicas, ..
            } => {
                *endpoint = crate::rpc::advertised(endpoint)?;
                if let Some(group) = replicas {
                    group.normalize()?;
                    if !group.endpoints.contains(endpoint) {
                        return Err(invalid("shard address must belong to the replica group"));
                    }
                }
            }
            Self::Replica { change, .. } => change.normalize()?,
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn owner(&self) -> u32 {
        match self {
            Self::Add { id, .. }
            | Self::Replica { id, .. }
            | Self::WithdrawPromotion { id, .. }
            | Self::Activate(id)
            | Self::Drain(id)
            | Self::Remove(id) => *id,
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub client: u64,
    pub sequence: u64,
    pub expected_version: u64,
    pub action: Action,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    pub request: Change,
    pub version: u64,
    pub complete: bool,
    pub promotion: Promotion,
    pub quorum: Option<Quorum>,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum Promotion {
    #[default]
    None,
    Waiting,
    Dispatching,
    Proposed,
    Uncertain,
    Confirmed,
    Withdrawn,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Quorum {
    pub voters: usize,
    pub confirmed: usize,
    /// The log index voters must have saved. Zero before the first observation.
    pub through: u64,
}
impl Receipt {
    pub fn pending(&self) -> bool {
        !self.complete && self.promotion != Promotion::Withdrawn
    }

    #[cfg(feature = "logging")]
    pub(crate) fn authorizes(&self, sent: &Receipt) -> bool {
        self == sent
            && self.pending()
            && match &self.request.action {
                Action::Replica {
                    change: crate::replication::ReplicaChange::Promote(_),
                    ..
                } => matches!(
                    self.promotion,
                    Promotion::Dispatching | Promotion::Proposed | Promotion::Uncertain
                ),
                Action::Replica { .. } => self.promotion == Promotion::None,
                _ => false,
            }
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Registry {
    pub version: u64,
    pub next_id: u32,
    pub shards: BTreeMap<u32, Shard>,
    pub receipts: BTreeMap<(u64, u64), Receipt>,
}
impl Registry {
    /// Publications may skip versions. A shrinking replica directory needs
    /// completed removals since the last view, in the same permanent group.
    pub(crate) fn continues(&self, old: &Shard, new: &Shard, version: u64) -> bool {
        if same_group_expanded(old, new) {
            return true;
        }
        let (Some(before), Some(after)) = (&old.replicas, &new.replicas) else {
            return false;
        };
        if !same_group(old, new) {
            return false;
        }
        let mut removals = 0;
        let mut additions = std::collections::BTreeSet::new();
        for receipt in self
            .receipts
            .values()
            .filter(|r| r.version > version && r.version <= self.version)
        {
            if let Action::Replica { id, change, .. } = &receipt.request.action {
                if *id == old.id {
                    match change {
                        crate::replication::ReplicaChange::Remove(_) if receipt.complete => {
                            removals += 1
                        }
                        crate::replication::ReplicaChange::AddLearner { endpoint, .. } => {
                            additions.insert(endpoint);
                        }
                        _ => {}
                    }
                }
            }
        }
        removals > 0
            && before
                .endpoints
                .iter()
                .filter(|e| !after.endpoints.contains(e))
                .count()
                <= removals
            && after
                .endpoints
                .iter()
                .all(|e| before.endpoints.contains(e) || additions.contains(e))
            && (old.endpoint == new.endpoint
                || !after.endpoints.contains(&old.endpoint)
                || additions.contains(&old.endpoint))
    }

    #[cfg(feature = "logging")]
    fn advance_promotion(&mut self, from: &Receipt, to: Promotion) -> Result<Receipt> {
        let key = (from.request.client, from.request.sequence);
        let current = self
            .receipts
            .get_mut(&key)
            .ok_or_else(|| invalid("unknown promotion request"))?;
        if current != from
            || !current.pending()
            || !matches!(
                (current.promotion, to),
                (Promotion::Waiting, Promotion::Dispatching)
                    | (
                        Promotion::Dispatching,
                        Promotion::Proposed | Promotion::Uncertain | Promotion::Waiting
                    )
            )
        {
            return Err(Error::new(
                ErrorCode::Busy,
                "promotion authorization changed",
            ));
        }
        self.version = self
            .version
            .checked_add(1)
            .ok_or_else(|| invalid("registry version exhausted"))?;
        current.promotion = to;
        current.version = self.version;
        Ok(current.clone())
    }

    #[cfg(feature = "logging")]
    fn withdraw(&mut self, owner: u32, key: (u64, u64)) -> Result<()> {
        let receipt = self
            .receipts
            .get_mut(&key)
            .ok_or_else(|| invalid("unknown promotion request"))?;
        if !matches!(receipt.request.action, Action::Replica {
            id, change: crate::replication::ReplicaChange::Promote(_), ..
        } if id == owner)
        {
            return Err(invalid("request is not a promotion on this shard"));
        }
        if receipt.complete || receipt.promotion != Promotion::Waiting {
            return Err(invalid(
                "only a waiting promotion can be withdrawn; inspect the original receipt",
            ));
        }
        receipt.promotion = Promotion::Withdrawn;
        receipt.version = self.version;
        Ok(())
    }

    pub fn bootstrap(manifest: &Manifest) -> Result<Self> {
        if manifest.nodes == 0
            || manifest.nodes > core::ID_LIMIT
            || manifest
                .nodes
                .checked_mul(manifest.workers)
                .is_none_or(|n| n > 256)
        {
            return Err(invalid("invalid registry size/worker budget"));
        }
        let mut shards = BTreeMap::new();
        for id in 0..manifest.nodes {
            let mut replicas = manifest.replica_groups.get(&id).cloned();
            if let Some(group) = &mut replicas {
                group.normalize()?;
            }
            let endpoint = manifest
                .peers
                .get(&id)
                .cloned()
                .or_else(|| replicas.as_ref()?.endpoints.first().cloned())
                .ok_or_else(|| invalid("missing bootstrap shard endpoint"))?;
            shards.insert(
                id,
                Shard {
                    id,
                    endpoint: crate::rpc::advertised(&endpoint)?,
                    replicas,
                    founder_label: None,
                    phase: core::ACTIVE,
                },
            );
        }
        let result = Self {
            version: 0,
            next_id: manifest.nodes,
            shards,
            receipts: BTreeMap::new(),
        };
        result.validate(manifest.workers)?;
        Ok(result)
    }
    pub(crate) fn encoded_bytes(&self) -> Result<u64> {
        bincode::serialized_size(self)
            .map(|bytes| bytes + 4)
            .map_err(|error| Error::new(ErrorCode::Capacity, error.to_string()))
    }
    pub fn validate(&self, workers: u32) -> Result<()> {
        // Other shards must leave space to withdraw each waiting promotion.
        // Dispatching can still return to Waiting on a definitive refusal.
        let reserved = self
            .receipts
            .values()
            .filter(|r| matches!(r.promotion, Promotion::Waiting | Promotion::Dispatching))
            .count() as u64;
        if self
            .encoded_bytes()?
            .saturating_add(reserved.saturating_mul(WITHDRAWAL_BYTES))
            > MAX_REGISTRY_BYTES
        {
            return Err(Error::new(ErrorCode::Capacity,
                "registry capacity reached; retained receipts are preserved and this change was not applied"));
        }
        let mut endpoints = std::collections::BTreeSet::new();
        let mut groups = std::collections::BTreeSet::new();
        // The existing receiver owns at most 256 stream lanes. Tombstoned IDs
        // retain recovery lanes, so budget all IDs ever admitted, not just live IDs.
        if workers == 0
            || self.next_id > core::ID_LIMIT
            || self.next_id.checked_mul(workers).is_none_or(|n| n > 256)
        {
            return Err(invalid("registry exceeds participant stream capacity"));
        }
        for (&id, shard) in &self.shards {
            if id != shard.id || id >= self.next_id || shard.phase > core::REMOVED {
                return Err(invalid("invalid shard identity/lifecycle"));
            }
            if let Some(group) = &shard.replicas {
                if group.group == 0 && (group.endpoints.len() > 1 || shard.founder_label.is_some())
                {
                    return Err(invalid("initial voters need an assigned group ID"));
                }
                if !groups.insert(group.group)
                    || shard
                        .founder_label
                        .is_some_and(|label| !groups.insert(label))
                {
                    return Err(invalid("replica group IDs must be unique"));
                }
            } else if shard.founder_label.is_some() {
                return Err(invalid("group assignment requires a replicated shard"));
            }
            let addresses = shard
                .replicas
                .as_ref()
                .map_or_else(|| vec![shard.endpoint.clone()], |r| r.endpoints.clone());
            if addresses.is_empty() || addresses.len() > 256 || !addresses.contains(&shard.endpoint)
            {
                return Err(invalid(
                    "shard endpoint must belong to its replica directory",
                ));
            }
            for address in addresses {
                if crate::rpc::advertised(&address)? != address || !endpoints.insert(address) {
                    return Err(invalid("invalid, duplicate or reused shard endpoint"));
                }
            }
        }
        Ok(())
    }
    pub fn endpoints(&self) -> BTreeMap<u32, String> {
        self.shards
            .iter()
            .map(|(&id, s)| (id, s.endpoint.clone()))
            .collect()
    }
    pub fn replicas(&self) -> BTreeMap<u32, ReplicaSet> {
        self.shards
            .iter()
            .filter_map(|(&id, s)| Some((id, s.replicas.clone()?)))
            .collect()
    }
    pub fn members(&self) -> Vec<u32> {
        self.shards
            .values()
            .filter(|s| core::can_participate(s.phase))
            .map(|s| s.id)
            .collect()
    }
    pub fn phase(&self, id: u32) -> u8 {
        self.shards.get(&id).map_or(core::REMOVED, |s| s.phase)
    }
}
impl Connection {
    #[cfg(feature = "logging")]
    pub(crate) fn bind_founder(
        &self,
        owner: u32,
        endpoint: &str,
        label: u64,
        group: u64,
    ) -> Result<()> {
        let endpoint = crate::rpc::advertised(endpoint)?;
        self.call(
            &Network::default(),
            BIND_FOUNDER,
            &crate::wire::encode(&(owner, endpoint, label, group))?,
        )?;
        Ok(())
    }

    pub fn replication(&self, owner: u32) -> Result<crate::replication::Report> {
        crate::wire::decode(&self.call(
            &Network::default(),
            REPLICATION,
            &crate::wire::encode(&owner)?,
        )?)
    }
    pub fn registry(&self) -> Result<Registry> {
        self.read_registry(&Network::default())
    }
    #[cfg(feature = "logging")]
    pub(crate) fn check_replica_move(&self, owner: u32) -> Result<()> {
        if self.registry()?.receipts.values().any(|r| {
            r.pending() && matches!(r.request.action, Action::Replica { id, .. } if id == owner)
        }) {
            return Err(Error::new(
                ErrorCode::Busy,
                "reopen at the saved address to finish the pending manager replica change",
            ));
        }
        Ok(())
    }
    pub(crate) fn read_registry(&self, network: &Network) -> Result<Registry> {
        crate::wire::decode(&self.call(network, REGISTRY, &[])?)
    }
    pub fn change(&self, request: &Change) -> Result<Receipt> {
        let mut request = request.clone();
        request.action.normalize()?;
        crate::wire::decode(&self.call(
            &Network::default(),
            CHANGE,
            &crate::wire::encode(&request)?,
        )?)
    }
}

#[cfg(feature = "logging")]
impl Host {
    /// Pin the founder's randomly allocated ID before enabling transactions.
    /// Repeating this publication after a lost reply cannot rebind a shard.
    pub(super) fn bind_founder(
        &self,
        owner: u32,
        endpoint: &str,
        label: u64,
        group: u64,
    ) -> Result<()> {
        let mut registry = self.log.registry()?;
        let shard = registry
            .shards
            .get_mut(&owner)
            .ok_or_else(|| invalid("unknown shard"))?;
        if !shard.bind_founder(endpoint, label, group)? {
            return Ok(());
        }
        let old = registry.version;
        registry.version = old
            .checked_add(1)
            .ok_or_else(|| invalid("registry version exhausted"))?;
        registry.validate(self.manifest.workers)?;
        self.log.save_registry(old, registry)
    }

    pub(super) fn registry_change(
        &self,
        actor: &mako_sharding::manager::Manager,
        mut request: Change,
    ) -> Result<Receipt> {
        request.action.normalize()?;
        let old = self.log.registry()?;
        let key = (request.client, request.sequence);
        if let Some(receipt) = old.receipts.get(&key) {
            if receipt.request != request {
                return Err(invalid("registry nonce reused with another request"));
            }
            return Ok(receipt.clone());
        }
        if request.expected_version != old.version {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "stale registry version",
            ));
        }
        let pending = old
            .receipts
            .values()
            .any(|r| r.pending() && r.request.action.owner() == request.action.owner());
        if pending && !matches!(request.action, Action::WithdrawPromotion { .. }) {
            return Err(Error::new(
                ErrorCode::Busy,
                "another operation on this shard is pending",
            ));
        }
        let mut next = old.clone();
        next.version = next
            .version
            .checked_add(1)
            .ok_or_else(|| invalid("registry version exhausted"))?;
        let mut complete = true;
        let mut promotion = Promotion::None;
        let mut quorum = None;
        match &request.action {
            Action::WithdrawPromotion {
                id,
                client,
                sequence,
            } => {
                next.withdraw(*id, (*client, *sequence))?;
            }
            Action::Replica {
                id,
                expected_index,
                change,
            } => {
                if !core::can_participate(old.phase(*id)) {
                    return Err(invalid(
                        "replica changes require an active or draining shard",
                    ));
                }
                let report =
                    crate::replication::call(&self.network, &self.cluster, &old, *id, None)?;
                if !core::can_reconfigure(old.phase(*id), pending, *expected_index, report.index) {
                    return Err(invalid("stale Raft membership index"));
                }
                report.validate_change(change)?;
                if matches!(change, crate::replication::ReplicaChange::Promote(_)) {
                    promotion = Promotion::Waiting;
                    // Reserve the full serialized size up front, even at the
                    // registry capacity limit. Completion needs no extra space.
                    quorum = Some(Quorum {
                        voters: report.voters.len() + 1,
                        confirmed: 0,
                        through: 0,
                    });
                }
                if let crate::replication::ReplicaChange::AddLearner { endpoint, .. } = change {
                    let group = next
                        .shards
                        .get_mut(id)
                        .and_then(|s| s.replicas.as_mut())
                        .ok_or_else(|| invalid("shard has no Raft group"))?;
                    if group.endpoints.contains(endpoint) {
                        return Err(invalid("replica endpoint already allocated"));
                    }
                    group.endpoints.push(endpoint.clone());
                }
                complete = false;
            }
            Action::Add {
                id,
                endpoint,
                replicas,
            } => {
                next.next_id = core::allocate(old.next_id, *id)
                    .ok_or_else(|| invalid("shard IDs cannot be reused or exceed capacity"))?;
                next.shards.insert(
                    *id,
                    Shard {
                        id: *id,
                        endpoint: endpoint.clone(),
                        replicas: replicas.clone(),
                        founder_label: None,
                        phase: core::JOINING,
                    },
                );
            }
            Action::Activate(id) => {
                let ready = self.publish_shard(&old, *id, false)?.ready;
                if !core::activate(old.phase(*id), ready) {
                    return Err(Error::new(ErrorCode::Busy, "joining shard is not ready"));
                }
                next.shards
                    .get_mut(id)
                    .ok_or_else(|| invalid("unknown shard"))?
                    .phase = core::ACTIVE;
            }
            Action::Drain(id) => {
                if !core::drain(old.phase(*id)) {
                    return Err(invalid("only an active shard can drain"));
                }
                next.shards.get_mut(id).unwrap().phase = core::DRAINING;
            }
            Action::Remove(id) => {
                let (owns, active) = actor
                    .retirement_status(*id)
                    .map_err(crate::storage::shard_error)?;
                if core::cancel(old.phase(*id), owns, active) {
                    // Never-active identities cannot have transaction obligations.
                    next.shards
                        .get_mut(id)
                        .ok_or_else(|| invalid("unknown shard"))?
                        .phase = core::REMOVED;
                } else {
                    if !core::seal(old.phase(*id), owns, active) {
                        return Err(Error::new(
                            ErrorCode::Busy,
                            "drain all ranges and finish migrations before removal",
                        ));
                    }
                    next.shards.get_mut(id).unwrap().phase = core::REMOVING;
                    complete = false;
                }
            }
        }
        let receipt = Receipt {
            request,
            version: next.version,
            complete,
            promotion,
            quorum,
        };
        next.receipts.insert(key, receipt.clone());
        next.validate(self.manifest.workers)?;
        self.log.save_registry(old.version, next.clone())?;
        // Notify the affected host only. Every running shard also polls. Do not
        // delay an administration reply on every offline or retired endpoint.
        let id = receipt.request.action.owner();
        if next.phase(id) != core::JOINING {
            let _ = self.publish_shard(&next, id, false);
        }
        Ok(receipt)
    }
    pub(super) fn publish_shard(
        &self,
        registry: &Registry,
        id: u32,
        retire: bool,
    ) -> Result<crate::membership::Report> {
        let shard = registry
            .shards
            .get(&id)
            .ok_or_else(|| invalid("unknown shard"))?;
        let address = if let Some(group) = &shard.replicas {
            self.network
                .find_leader(id, group, Duration::from_secs(1))?
        } else {
            shard.endpoint.clone()
        };
        match self.network.call(
            &address,
            Message::ShardRegistry {
                cluster: self.cluster.clone(),
                payload: crate::wire::encode(registry)?,
                retire,
            },
            Duration::from_secs(3),
        )? {
            Reply::Migration { status: 0, payload } => crate::wire::decode(&payload),
            Reply::Error(error) => Err(error),
            _ => Err(Error::new(
                ErrorCode::Busy,
                "shard membership operation pending",
            )),
        }
    }
    fn advance_promotion(&self, from: &Receipt, to: Promotion) -> Result<Receipt> {
        // Other shards can change the registry while the network call runs.
        // Compare the receipt itself, then CAS the freshly read registry.
        let mut next = self.log.registry()?;
        let version = next.version;
        let receipt = next.advance_promotion(from, to)?;
        self.log.save_registry(version, next)?;
        Ok(receipt)
    }

    pub(super) fn reconcile_registry(&self) -> Result<()> {
        let old = self.log.registry()?;
        let pending: Vec<_> = old.receipts.iter().filter(|(_, r)| r.pending()).collect();
        if pending.is_empty() {
            return Ok(());
        }
        // A disconnected or prepared shard must not block unrelated retirements.
        let index = self
            .retirement_cursor
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            % pending.len();
        let (&key, receipt) = pending[index];
        if let Action::Replica {
            id,
            expected_index,
            change,
        } = &receipt.request.action
        {
            if let crate::replication::ReplicaChange::Promote(peer) = change {
                match receipt.promotion {
                    Promotion::Waiting => {
                        // Polling a lagging or offline learner grants no right
                        // to propose. Withdrawal can win until the following CAS.
                        let group = old
                            .shards
                            .get(id)
                            .and_then(|s| s.replicas.as_ref())
                            .ok_or_else(|| invalid("shard has no Raft group"))?;
                        let (leader, report) = crate::replication::call_group(
                            &*self.network,
                            &self.cluster,
                            *id,
                            group,
                            None,
                        )?;
                        if report.index != *expected_index
                            || !report
                                .learner_status
                                .iter()
                                .any(|p| p.id == *peer && p.ready)
                        {
                            return Ok(());
                        }
                        let sent = self.advance_promotion(receipt, Promotion::Dispatching)?;
                        let state = match crate::replication::dispatch(
                            &*self.network,
                            &self.cluster,
                            &leader,
                            group.group,
                            sent.clone(),
                        ) {
                            Ok(crate::replication::Dispatch::Refused) => Promotion::Waiting,
                            Ok(crate::replication::Dispatch::Proposed) => Promotion::Proposed,
                            Err(_) => Promotion::Uncertain,
                        };
                        self.advance_promotion(&sent, state)?;
                        return Ok(());
                    }
                    Promotion::Dispatching => {
                        // Restart or manager hand-off during the first RPC.
                        // Invalidate its authorization before any retry. Even a
                        // late refusal cannot reopen withdrawal after this CAS.
                        self.advance_promotion(receipt, Promotion::Uncertain)?;
                        return Ok(());
                    }
                    Promotion::Proposed | Promotion::Uncertain => {}
                    _ => return Err(invalid("invalid pending promotion")),
                }
            }
            let report = crate::replication::call(
                &self.network,
                &self.cluster,
                &old,
                *id,
                Some(receipt.clone()),
            )?;
            if !core::replica_complete(*expected_index, report.index, report.completed(change)) {
                return Err(Error::new(ErrorCode::Busy, "replica change not committed"));
            }
            let mut next = old.clone();
            next.version = next
                .version
                .checked_add(1)
                .ok_or_else(|| invalid("registry version exhausted"))?;
            if matches!(change, crate::replication::ReplicaChange::Remove(_)) {
                // Only a fresh report of the committed removal can release
                // an address. Keep surviving seeds in their original order.
                let shard = next
                    .shards
                    .get_mut(id)
                    .ok_or_else(|| invalid("unknown shard"))?;
                let group = shard
                    .replicas
                    .as_mut()
                    .ok_or_else(|| invalid("missing replica group"))?;
                let live = report
                    .voters
                    .iter()
                    .chain(&report.learners)
                    .map(|p| &p.endpoint)
                    .collect::<std::collections::BTreeSet<_>>();
                group.endpoints.retain(|endpoint| live.contains(endpoint));
                if group.endpoints.len() != live.len() || report.voters.is_empty() {
                    return Err(invalid(
                        "committed membership differs from registered addresses",
                    ));
                }
                if !group.endpoints.contains(&shard.endpoint) {
                    shard.endpoint = report.voters[0].endpoint.clone();
                }
                next.validate(self.manifest.workers)?;
            }
            let receipt = next.receipts.get_mut(&key).unwrap();
            if matches!(change, crate::replication::ReplicaChange::Promote(_)) {
                receipt.promotion = Promotion::Confirmed;
                receipt.quorum = Some(Quorum {
                    voters: report.voters.len(),
                    confirmed: report.membership_confirmed,
                    through: report.membership_confirmation_index,
                });
            }
            receipt.complete = true;
            receipt.version = next.version;
            self.log.save_registry(old.version, next)?;
            return Ok(());
        }
        let Action::Remove(id) = receipt.request.action else {
            return Err(invalid("invalid pending registry operation"));
        };
        let report = self.publish_shard(&old, id, true)?;
        if !core::retire(
            old.phase(id),
            report.closed,
            report.drained,
            report.participants,
            report.coordinators,
        ) {
            return Err(Error::new(
                ErrorCode::Busy,
                "transaction obligations still retained",
            ));
        }
        let mut next = old.clone();
        next.version = next
            .version
            .checked_add(1)
            .ok_or_else(|| invalid("registry version exhausted"))?;
        next.shards.get_mut(&id).unwrap().phase = core::REMOVED;
        let receipt = next.receipts.get_mut(&key).unwrap();
        receipt.complete = true;
        receipt.version = next.version;
        self.log.save_registry(old.version, next.clone())?;
        let _ = self.publish_shard(&next, id, false);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "logging")]
    fn waiting_promotion() -> Receipt {
        Receipt {
            request: Change {
                client: 1,
                sequence: 2,
                expected_version: 0,
                action: Action::Replica {
                    id: 0,
                    expected_index: 7,
                    change: crate::replication::ReplicaChange::Promote(3),
                },
            },
            version: 1,
            complete: false,
            promotion: Promotion::Waiting,
            quorum: Some(Quorum {
                voters: 3,
                confirmed: 0,
                through: 0,
            }),
        }
    }

    #[cfg(feature = "logging")]
    #[test]
    fn withdrawal_serializes_with_first_dispatch_and_never_reopens_an_unknown_attempt() {
        let mut initial = registry();
        initial.version = 1;
        let key = (1, 2);
        let waiting = waiting_promotion();
        initial.receipts.insert(key, waiting.clone());
        assert!(!waiting.authorizes(&waiting));
        let mut malformed = waiting.clone();
        malformed.promotion = Promotion::None;
        assert!(!malformed.authorizes(&malformed));
        let mut cancelled = initial.clone();
        cancelled.version += 1;
        assert!(cancelled.withdraw(1, key).is_err());
        assert!(cancelled.withdraw(0, (1, 3)).is_err());
        cancelled.withdraw(0, key).unwrap();
        assert!(!cancelled.receipts[&key].pending());
        assert!(!cancelled.receipts[&key].complete);
        assert!(cancelled
            .advance_promotion(&waiting, Promotion::Dispatching)
            .is_err());

        let sent = initial
            .advance_promotion(&waiting, Promotion::Dispatching)
            .unwrap();
        assert!(sent.authorizes(&sent));
        assert!(!cancelled.receipts[&key].authorizes(&sent));
        assert!(initial.withdraw(0, key).is_err());
        for state in [Promotion::Proposed, Promotion::Uncertain] {
            let mut recovered = initial.clone();
            let receipt = recovered.advance_promotion(&sent, state).unwrap();
            assert!(!receipt.authorizes(&sent));
            assert!(receipt.authorizes(&receipt));
            assert!(recovered.withdraw(0, key).is_err());
            // A late refusal from the previous manager cannot rearm a retry.
            assert!(recovered
                .advance_promotion(&sent, Promotion::Waiting)
                .is_err());
            assert!(recovered
                .advance_promotion(&receipt, Promotion::Waiting)
                .is_err());
            assert_eq!(recovered.receipts[&key], receipt);
        }
        // A definitive rejection of the sole first attempt allows withdrawal.
        let again = initial
            .advance_promotion(&sent, Promotion::Waiting)
            .unwrap();
        assert!(!again.authorizes(&sent));
        let second = initial
            .advance_promotion(&again, Promotion::Dispatching)
            .unwrap();
        assert!(!second.authorizes(&sent));
        initial
            .advance_promotion(&second, Promotion::Waiting)
            .unwrap();
        initial.withdraw(0, key).unwrap();
    }

    #[cfg(feature = "logging")]
    #[test]
    fn filling_the_registry_preserves_room_for_a_withdrawal_after_a_refusal() {
        let mut full = registry();
        let key = (1, 2);
        full.version = 1;
        full.receipts.insert(key, waiting_promotion());
        let sent = full
            .advance_promotion(&waiting_promotion(), Promotion::Dispatching)
            .unwrap();
        let filler = |sequence| Receipt {
            request: Change {
                client: 2,
                sequence,
                expected_version: sequence - 1,
                action: Action::Drain(0),
            },
            version: sequence,
            complete: true,
            promotion: Promotion::None,
            quorum: None,
        };
        let size = bincode::serialized_size(&((2u64, 1u64), filler(1))).unwrap();
        let count = (MAX_REGISTRY_BYTES - full.encoded_bytes().unwrap()) / size;
        for sequence in 1..=count {
            full.receipts.insert((2, sequence), filler(sequence));
        }
        full.version += count;
        assert!(full.encoded_bytes().unwrap() <= MAX_REGISTRY_BYTES);
        assert_eq!(full.validate(2).unwrap_err().code, ErrorCode::Capacity);
        let _ = full.receipts.split_off(&(2, count - 1));
        full.validate(2).unwrap();
        full.advance_promotion(&sent, Promotion::Waiting).unwrap();
        full.validate(2).unwrap();
        let expected_version = full.version;
        full.version += 1;
        full.withdraw(0, key).unwrap();
        let before = full.encoded_bytes().unwrap();
        full.receipts.insert(
            (3, 1),
            Receipt {
                request: Change {
                    client: 3,
                    sequence: 1,
                    expected_version,
                    action: Action::WithdrawPromotion {
                        id: 0,
                        client: key.0,
                        sequence: key.1,
                    },
                },
                version: full.version,
                complete: true,
                promotion: Promotion::None,
                quorum: None,
            },
        );
        assert_eq!(full.encoded_bytes().unwrap() - before, WITHDRAWAL_BYTES);
        full.validate(2).unwrap();
    }

    fn registry() -> Registry {
        Registry::bootstrap(&Manifest {
            workers: 2,
            nodes: 1,
            tables: Vec::new(),
            warehouses_per_shard: 0,
            peers: BTreeMap::from([(0, "127.0.0.1:42001".into())]),
            replica_groups: BTreeMap::new(),
            durable_shards: true,
        })
        .unwrap()
    }
    #[cfg(feature = "logging")]
    #[test]
    fn a_founder_can_bind_its_registered_endpoint_once() {
        let mut registry = registry();
        let shard = registry.shards.get_mut(&0).unwrap();
        let first = shard.endpoint.clone();
        let other = "127.0.0.1:42002";
        shard.replicas = Some(ReplicaSet {
            group: 17,
            endpoints: vec![first.clone()],
        });
        let original = shard.clone();
        assert!(shard.bind_founder(other, 17, 42).is_err());
        assert!(shard.bind_founder(&first, 18, 42).is_err());
        assert!(shard.bind_founder(&first, 17, 0).is_err());
        assert_eq!(*shard, original);
        assert!(shard.bind_founder(&first, 17, 42).unwrap());
        let bound = shard.clone();
        assert!(!shard.bind_founder(&first, 17, 42).unwrap());
        assert!(shard.bind_founder(&first, 17, 43).is_err());
        assert!(shard.bind_founder(&first, 42, 43).is_err());
        assert_eq!(*shard, bound);
        assert!(same_group_expanded(&original, &bound));
        assert!(!same_group_expanded(&bound, &original));
        shard
            .replicas
            .as_mut()
            .unwrap()
            .endpoints
            .push(other.into());
        assert!(same_group_expanded(&original, shard));
        assert!(same_group_expanded(&bound, shard));
        let mut changed = shard.clone();
        changed.replicas.as_mut().unwrap().group = 43;
        assert!(!same_group_expanded(&bound, &changed));
        changed.founder_label = None;
        assert!(changed.bind_founder(&first, 43, 44).is_err());
        changed.replicas.as_mut().unwrap().group = 0;
        registry.validate(2).unwrap();
        assert_eq!(registry.replicas()[&0].group, 42);
        registry.shards.insert(0, changed);
        assert!(registry.validate(2).is_err());
    }
    #[test]
    fn retiring_replica_endpoints_requires_new_completed_removals_in_the_same_group() {
        let mut registry = registry();
        let mut old = registry.shards[&0].clone();
        let other = "127.0.0.1:42002".to_owned();
        old.replicas = Some(ReplicaSet {
            group: 77,
            endpoints: vec![old.endpoint.clone(), other.clone()],
        });
        let mut new = old.clone();
        new.replicas.as_mut().unwrap().endpoints.remove(0);
        new.endpoint = other;
        assert!(!registry.continues(&old, &new, 1));
        registry.version = 2;
        let key = (9, 1);
        registry.receipts.insert(
            key,
            Receipt {
                version: 2,
                request: Change {
                    client: key.0,
                    sequence: key.1,
                    expected_version: 1,
                    action: Action::Replica {
                        id: 0,
                        expected_index: 8,
                        change: crate::replication::ReplicaChange::Remove(1),
                    },
                },
                complete: false,
                promotion: Promotion::None,
                quorum: None,
            },
        );
        assert!(!registry.continues(&old, &new, 1));
        let receipt = registry.receipts.get_mut(&key).unwrap();
        receipt.complete = true;
        receipt.version = 3;
        assert!(!registry.continues(&old, &new, 1));
        registry.version = 3;
        assert!(registry.continues(&old, &new, 1));
        assert!(!registry.continues(&old, &new, 3));
        let mut foreign = new.clone();
        foreign.replicas.as_mut().unwrap().group = 78;
        assert!(!registry.continues(&old, &foreign, 1));
        let mut extra = new.clone();
        extra
            .replicas
            .as_mut()
            .unwrap()
            .endpoints
            .push("127.0.0.1:42003".into());
        assert!(!registry.continues(&old, &extra, 1));
        old.replicas
            .as_mut()
            .unwrap()
            .endpoints
            .push("127.0.0.1:42004".into());
        assert!(!registry.continues(&old, &new, 1));
    }

    #[test]
    fn manager_canonicalizes_before_comparing_and_persisting_addresses() {
        let mut manifest = Manifest {
            workers: 1,
            nodes: 1,
            tables: Vec::new(),
            warehouses_per_shard: 0,
            peers: BTreeMap::from([(0, "127.0.0.1:07001".into())]),
            replica_groups: BTreeMap::from([(
                0,
                ReplicaSet {
                    group: 7,
                    endpoints: vec!["127.0.0.1:7001".into()],
                },
            )]),
            durable_shards: true,
        };
        let registry = Registry::bootstrap(&manifest).unwrap();
        assert_eq!(registry.shards[&0].endpoint, "127.0.0.1:7001");
        let group = manifest.replica_groups.get_mut(&0).unwrap();
        group.endpoints.push("127.0.0.1:07001".into());
        assert!(Registry::bootstrap(&manifest).is_err());
        manifest.replica_groups.clear();
        for bad in [
            "localhost:1234",
            "[::1]:5",
            "127.0.0.1:0",
            "0.0.0.0:3",
            "224.0.0.1:2",
        ] {
            manifest.peers.insert(0, bad.into());
            assert_eq!(
                Registry::bootstrap(&manifest).unwrap_err().code,
                ErrorCode::Invalid,
                "{bad}"
            );
        }
    }

    #[test]
    fn identity_budget_counts_tombstones_and_rejects_overlapping_replica_endpoints() {
        let mut registry = registry();
        registry.next_id = 129;
        assert!(registry.validate(2).is_err());
        registry.next_id = 128;
        registry.shards.get_mut(&0).unwrap().phase = core::REMOVED;
        assert!(registry.validate(2).is_ok());
        registry.shards.insert(
            127,
            Shard {
                id: 127,
                founder_label: None,
                phase: core::JOINING,
                endpoint: "127.0.0.1:42002".into(),
                replicas: Some(ReplicaSet {
                    group: 7,
                    endpoints: vec!["127.0.0.1:42002".into(), "127.0.0.1:42001".into()],
                }),
            },
        );
        assert!(
            registry.validate(2).is_err(),
            "tombstone endpoint still belongs to its original identity"
        );
        registry
            .shards
            .get_mut(&127)
            .unwrap()
            .replicas
            .as_mut()
            .unwrap()
            .endpoints
            .pop();
        assert!(registry.validate(2).is_ok());
        registry.shards.get_mut(&127).unwrap().endpoint = "127.0.0.1:42003".into();
        assert!(
            registry.validate(2).is_err(),
            "default endpoint must be a group member"
        );
    }
}

#[cfg(test)]
mod capacity_tests {
    use crate::{
        manager::{
            registry::{Action, Change, Receipt, Registry, MAX_REGISTRY_BYTES},
            Manifest,
        },
        wire::{self, ErrorCode, Reply},
    };
    #[test]
    fn registry_capacity_rejects_unreadable_state_without_dropping_receipts() {
        let manifest = Manifest {
            workers: 1,
            nodes: 1,
            tables: vec![],
            warehouses_per_shard: 0,
            peers: [(0, "127.0.0.1:1".into())].into(),
            replica_groups: Default::default(),
            durable_shards: true,
        };
        let mut registry = Registry::bootstrap(&manifest).unwrap();
        for sequence in 1..=80_000u64 {
            registry.receipts.insert(
                (1, sequence),
                Receipt {
                    request: Change {
                        client: 1,
                        sequence,
                        expected_version: sequence - 1,
                        action: Action::Drain(0),
                    },
                    version: sequence,
                    complete: true,
                    promotion: Default::default(),
                    quorum: None,
                },
            );
        }
        registry.version = 80_000;
        assert!(registry.encoded_bytes().unwrap() > MAX_REGISTRY_BYTES);
        assert_eq!(registry.validate(1).unwrap_err().code, ErrorCode::Capacity);
        assert_eq!(registry.receipts.len(), 80_000);
        let _second_half = registry.receipts.split_off(&(1, 40_001));
        registry.validate(1).unwrap();
        let payload = wire::encode(&registry).unwrap();
        let reply = wire::encode(&Reply::Migration { status: 0, payload }).unwrap();
        assert!(reply.len() < wire::MAX_BYTES);
    }
}
