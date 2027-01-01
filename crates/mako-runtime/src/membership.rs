//! Runtime effects for the independently verified logical-shard lifecycle.
use crate::{
    manager::{
        registry::{core, Registry},
        Connection,
    },
    rpc::{Network, Respond},
    storage::Store,
    wire::*,
};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::{
    sync::{mpsc, Arc, Weak},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

struct View {
    registry: Arc<Registry>,
    term: Option<u64>,
    cut: Option<u64>,
}
pub(crate) struct Membership {
    pub connection: Connection,
    network: Arc<Network>,
    workers: u32,
    view: RwLock<View>,
    completed: Mutex<(
        Option<u64>,
        std::collections::BTreeSet<sto_core::protocol::journal::TransactionId>,
    )>,
}
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Report {
    pub ready: bool,
    pub closed: bool,
    pub drained: bool,
    pub participants: bool,
    pub coordinators: bool,
}
impl Membership {
    pub fn attach(
        store: &Arc<Store>,
        connection: Connection,
        workers: u32,
        network: Arc<Network>,
    ) -> Result<Arc<Self>> {
        if let Some(old) = store.membership.get() {
            if old.connection != connection {
                return Err(Error::new(ErrorCode::Invalid, "shard manager changed"));
            }
            return Ok(old.clone());
        }
        let registry = connection.read_registry(&network)?;
        registry.validate(workers)?;
        if !registry.shards.contains_key(&store.owner) {
            return Err(Error::new(ErrorCode::Invalid, "unregistered shard"));
        }
        let value = Arc::new(Self {
            connection,
            network,
            workers,
            view: RwLock::new(View {
                registry: Arc::new(registry),
                term: None,
                cut: None,
            }),
            completed: Mutex::new((None, Default::default())),
        });
        store
            .membership
            .set(value.clone())
            .map_err(|_| Error::new(ErrorCode::Busy, "membership already attached"))?;
        Ok(value)
    }
    pub fn snapshot(&self) -> Arc<Registry> {
        self.view.read().registry.clone()
    }
    pub fn refresh(&self, store: &Store) -> Result<()> {
        let term = store.log.replica_status(store.owner).term;
        let registry = self.connection.read_registry(&self.network)?;
        self.install(store, registry)?;
        let mut view = self.view.write();
        let status = store.log.replica_status(store.owner);
        if status.term != term || !status.leader {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "data authority changed during membership refresh",
            ));
        }
        // Only a fresh manager read in this data term certifies admission.
        // Unsolicited/delayed publications may update state but never certify it.
        view.term = Some(term);
        Ok(())
    }
    pub fn install(&self, store: &Store, registry: Registry) -> Result<()> {
        registry.validate(self.workers)?;
        let mut view = self.view.write();
        if registry.version < view.registry.version {
            return Ok(());
        }
        if !core::accept_version(
            view.registry.version,
            registry.version,
            *view.registry == registry,
        ) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "conflicting membership publication",
            ));
        }
        if registry.next_id < view.registry.next_id
            || view.registry.shards.iter().any(|(id, old)| {
                registry.shards.get(id).is_none_or(|new| {
                    !registry.continues(old, new, view.registry.version)
                        || new.phase < old.phase
                })
            })
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "registry changed a permanent identity or regressed lifecycle",
            ));
        }
        let next = registry.phase(store.owner);
        view.registry = Arc::new(registry);
        if next >= core::REMOVING && view.cut.is_none() {
            view.cut = Some(store.epochs.cut()?);
        }
        Ok(())
    }
    pub fn enter(&self, store: &Store, coordinator: bool) -> Result<crate::epoch::Pin> {
        let term = store.log.replica_status(store.owner).term;
        if self.view.read().term != Some(term) {
            self.refresh(store)?;
        }
        let view = self.view.read();
        let phase = view.registry.phase(store.owner);
        if view.term != Some(term)
            || !(if coordinator {
                core::can_coordinate(phase)
            } else {
                core::can_participate(phase)
            })
        {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "shard is not admitting this transaction role",
            ));
        }
        // Installation holds the write lock through its epoch cut. Every
        // successful admission is therefore either protected or rejected.
        Ok(store.epochs.enter())
    }
    pub fn origin(&self, id: u32) -> bool {
        core::can_coordinate(self.view.read().registry.phase(id))
    }
    pub fn known(&self, id: u32) -> bool {
        self.view.read().registry.shards.contains_key(&id)
    }
    pub fn retired(&self, id: u32) -> bool {
        self.view
            .read()
            .registry
            .shards
            .get(&id)
            .is_some_and(|s| s.phase == core::REMOVED)
    }
    fn retire(&self, store: Arc<Store>, network: Arc<Network>) -> Result<Report> {
        let service = crate::receiver::ParticipantService::for_store(&store, network.clone())?;
        service.recover()?;
        let (phase, cut) = {
            let view = self.view.read();
            (view.registry.phase(store.owner), view.cut)
        };
        let mut report = Report {
            ready: true,
            closed: phase >= core::REMOVING,
            ..Default::default()
        };
        if !report.closed {
            return Ok(report);
        }
        // Do not race a live coordinator's commit; its epoch must drain first.
        // Restored prepares retain pins until participant recovery resolves the
        // authoritative decision. An unavailable authority keeps removal pending.
        report.drained = store.epochs.drained(
            cut.ok_or_else(|| Error::new(ErrorCode::Invalid, "missing retirement cut"))?,
        )?;
        let entries = store.journal.entries()?;
        report.participants = !entries.iter().any(|e| e.unresolved());
        if !report.drained || !report.participants {
            return Ok(report);
        }
        let term = store.log.replica_status(store.owner).term;
        let mut completed = self.completed.lock();
        if completed.0 != Some(term) {
            *completed = (Some(term), Default::default());
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        for entry in entries
            .iter()
            .filter(|e| e.begun && e.transaction.id.coordinator == store.owner)
        {
            let id = entry.transaction.id;
            if completed.1.contains(&id) {
                continue;
            }
            if Instant::now() >= deadline {
                return Ok(report);
            }
            crate::client::resolve_transaction(
                network.clone(),
                store.clone(),
                id,
                Duration::from_millis(300),
            )?;
            completed.1.insert(id);
        }
        report.coordinators = true;
        Ok(report)
    }
}

/// A bounded worker keeps recovery RPCs off the SRPC reactor and participant
/// control thread; resolution may call that same participant service.
pub(crate) struct Worker {
    pub send: Option<mpsc::SyncSender<(Message, Respond)>>,
    thread: Option<JoinHandle<()>>,
}
impl Worker {
    pub fn start(store: &Arc<Store>, network: Arc<Network>) -> Result<Self> {
        let weak: Weak<Store> = Arc::downgrade(store);
        let (send, receive) = mpsc::sync_channel::<(Message, Respond)>(16);
        let thread = thread::Builder::new()
            .name("shard-membership".into())
            .spawn(move || {
                while let Ok((message, respond)) = receive.recv() {
                    let Some(store) = weak.upgrade() else {
                        respond(Reply::Error(Error::new(ErrorCode::Closed, "shard stopped")));
                        continue;
                    };
                    if let Message::ConfirmLeader {
                        owner,
                        group,
                        term,
                        timeout_ms,
                    } = message
                    {
                        respond(crate::replication::confirm_leader(
                            &store, owner, group, term, timeout_ms,
                        ));
                        continue;
                    }
                    let result = (|| {
                        if let Message::ShardReplication {cluster, payload} = &message {
                            return crate::replication::handle(&store, &network, cluster, payload);
                        }
                        let membership = store
                            .membership
                            .get()
                            .ok_or_else(|| Error::new(ErrorCode::Invalid, "unmanaged shard"))?;
                        let Message::ShardRegistry {
                            cluster,
                            payload,
                            retire,
                        } = message
                        else {
                            return Err(Error::new(ErrorCode::Invalid, "wrong membership message"));
                        };
                        if cluster != membership.connection.cluster {
                            return Err(Error::new(ErrorCode::Invalid, "foreign registry"));
                        }
                        membership.install(&store, crate::wire::decode(&payload)?)?;
                        let report = if retire {
                            membership.retire(store.clone(), network.clone())?
                        } else {
                            Report {
                                ready: store.log.ready()
                                    && mako_sharding::runtime::runtime()
                                        .node(store.owner)
                                        .is_ok_and(|n| n.ready()),
                                ..Default::default()
                            }
                        };
                        crate::wire::encode(&report)
                    })();
                    respond(match result {
                        Ok(payload) => Reply::Migration { status: 0, payload },
                        Err(e) => Reply::Error(e),
                    });
                }
            })
            .map_err(|e| Error::new(ErrorCode::Fatal, e.to_string()))?;
        Ok(Self {
            send: Some(send),
            thread: Some(thread),
        })
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.send.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(all(test, feature = "rocksdb-engine"))]
mod tests {
    use super::*;
    use crate::{
        manager::registry::Shard,
        storage::{test_store::TestStore, MemoryLog},
    };

    fn fixture(root: &std::path::Path) -> (TestStore, Arc<Membership>) {
        let store = Store::with_engine(
            0,
            false,
            Arc::new(MemoryLog::new(0)),
            mako_storage_rocksdb::database(root.join("rows"), 0, false).unwrap(),
        )
        .unwrap();
        let registry = Registry {
            version: 0,
            next_id: 1,
            shards: std::collections::BTreeMap::from([(
                0,
                Shard {
                    id: 0,
                    endpoint: "127.0.0.1:42001".into(),
                    replicas: None,
                    founder_label: None,
                    phase: core::ACTIVE,
                },
            )]),
            receipts: Default::default(),
        };
        let membership = Arc::new(Membership {
            connection: Connection {
                cluster: "membership-unit".into(),
                endpoints: vec![],
            },
            network: Arc::new(Network::default()),
            workers: 1,
            view: RwLock::new(View {
                registry: Arc::new(registry.clone()),
                term: None,
                cut: None,
            }),
            completed: Mutex::new((None, Default::default())),
        });
        assert!(store.membership.set(membership.clone()).is_ok());
        membership.install(&store, registry).unwrap();
        membership.view.write().term = Some(store.log.replica_status(store.owner).term);
        (TestStore(store), membership)
    }
    #[test]
    fn removing_closes_admission_and_waits_for_existing_transaction_pins() {
        let root = tempfile::tempdir().unwrap();
        let (store, membership) = fixture(root.path());
        let coordinator = store.protect_coordinator().unwrap();
        let mut registry = (*membership.snapshot()).clone();
        registry.version += 1;
        registry.shards.get_mut(&0).unwrap().phase = core::DRAINING;
        membership.install(&store, registry.clone()).unwrap();
        assert!(store.protect_coordinator().is_err());
        let participant = store.protect().unwrap();
        registry.version += 1;
        registry.shards.get_mut(&0).unwrap().phase = core::REMOVING;
        membership.install(&store, registry).unwrap();
        assert!(store.protect().is_err());
        let network = Arc::new(Network::default());
        let report = membership.retire(store.clone(), network.clone()).unwrap();
        assert!(report.closed);
        assert!(!report.drained);
        assert!(!report.coordinators);
        drop(coordinator);
        assert!(
            !membership
                .retire(store.clone(), network.clone())
                .unwrap()
                .drained
        );
        drop(participant);
        let report = membership.retire(store.clone(), network).unwrap();
        assert!(core::retire(
            core::REMOVING,
            report.closed,
            report.drained,
            report.participants,
            report.coordinators
        ));
        drop(store);
        mako_storage_rocksdb::database(root.path().join("rows"), 0, false).unwrap();
    }
    #[test]
    fn publications_cannot_regress_membership_rebind_identity_or_refresh_a_new_term_with_stale_state(
    ) {
        let root = tempfile::tempdir().unwrap();
        let (store, membership) = fixture(root.path());
        let original = (*membership.snapshot()).clone();
        let mut next = original.clone();
        next.version = 1;
        next.shards.get_mut(&0).unwrap().phase = core::DRAINING;
        membership.install(&store, next.clone()).unwrap();
        membership.install(&store, original.clone()).unwrap();
        assert_eq!(*membership.snapshot(), next);
        let mut conflicting = next.clone();
        conflicting.shards.get_mut(&0).unwrap().phase = core::ACTIVE;
        assert!(membership.install(&store, conflicting.clone()).is_err());
        conflicting.version += 1;
        assert!(membership.install(&store, conflicting).is_err());
        let mut rebound = next.clone();
        rebound.version += 1;
        rebound.shards.get_mut(&0).unwrap().endpoint = "127.0.0.1:42002".into();
        assert!(membership.install(&store, rebound).is_err());
        membership.view.write().term = None;
        membership.install(&store, next.clone()).unwrap();
        assert_eq!(
            membership.view.read().term,
            None,
            "even an equal publication cannot certify a new term"
        );
        membership.install(&store, original).unwrap();
        assert_eq!(
            membership.view.read().term,
            None,
            "a stale publication cannot certify current membership"
        );
        assert!(
            store.protect().is_err(),
            "new authority must contact its manager before admission"
        );
    }
}
