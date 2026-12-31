//! Embedded databases with independent application stores and one shared journal.
use super::{convert, Owner, TIMEOUT};
use crate::{Error, Options, ReplicationOptions, Result, DB};
#[cfg(feature = "s3-sim")]
pub use mako_runtime::node::group::Simulator;
pub use mako_runtime::node::group::StoragePlacement;
use mako_runtime::node::group::{Member, RunningGroup};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

/// Trusted host configuration for this node. Each Raft replica has its own
/// local root and journal placement. Retain the root even with simulated S3.
/// Replicated groups validate the peer directory and bind only Raft addresses.
#[derive(Clone, Debug)]
pub struct GroupOptions {
    pub root: PathBuf,
    pub create: bool,
    pub replication: Option<ReplicationOptions>,
    pub promotion: crate::PromotionLimits,
    pub journal: StoragePlacement,
    /// One threshold for the shared journal. None retains its saved setting.
    pub checkpoint_bytes: Option<u64>,
}

impl GroupOptions {
    /// Reopen an existing local group. Set `create` for initial bootstrap.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            create: false,
            replication: None,
            promotion: crate::PromotionLimits::default(),
            journal: StoragePlacement::Local,
            checkpoint_bytes: None,
        }
    }

    fn members(&self, applications: Vec<ApplicationOptions>) -> Result<Vec<Member>> {
        if self.checkpoint_bytes == Some(0) {
            return Err(Error::invalid("checkpoint bytes must be positive"));
        }
        let mut replication = self.replication.clone();
        if let Some(replication) = &mut replication {
            replication.normalize()?;
        }
        let mut options = Options {
            replication,
            promotion: self.promotion,
            ..Options::default()
        };
        let mut members = Vec::with_capacity(applications.len());
        for app in applications {
            options.masstree = app.masstree;
            options.max_transactions = app.max_transactions;
            options.history = app.history;
            let directory = self.root.join("databases").join(app.id.to_string());
            let config = DB::raw_config(
                &options,
                &directory,
                self.root.clone(),
                self.create,
                app.column_families,
            )?;
            members.push(Member {
                id: app.id,
                config,
                placement: app.placement,
            });
        }
        Ok(members)
    }
}

/// One application database. The host maps users to stable, nonzero IDs.
/// Each simulated S3 placement is scoped to its replica and database ID.
/// The default column family is always present, even if omitted here.
#[derive(Clone, Debug)]
pub struct ApplicationOptions {
    pub id: u64,
    pub placement: StoragePlacement,
    pub column_families: Vec<String>,
    pub masstree: bool,
    pub max_transactions: u32,
    /// This member's startup defaults. Live changes use its DB handle and
    /// follow its own ordered commands across restart and election.
    pub history: crate::HistoryOptions,
}

impl ApplicationOptions {
    pub fn new(id: u64) -> Self {
        let defaults = Options::default();
        Self {
            id,
            placement: StoragePlacement::Local,
            column_families: Vec::new(),
            masstree: defaults.masstree,
            max_transactions: defaults.max_transactions,
            history: defaults.history,
        }
    }
}

/// A fixed set of application databases on one local or replicated journal.
/// Transactions, snapshots, and column-family handles belong to one database.
///
/// ```no_run
/// use mako_rocksdb::{ApplicationOptions, DatabaseGroup, GroupOptions};
///
/// let mut host = GroupOptions::new("node-1");
/// host.create = true;
/// let shared = ApplicationOptions::new(1);
/// let dedicated = ApplicationOptions::new(2);
/// let group = DatabaseGroup::open(host, vec![shared, dedicated])?;
/// group.database(2)?.put(b"key", b"value")?;
/// group.checkpoint()?;
/// # Ok::<(), mako_rocksdb::Error>(())
/// ```
pub struct DatabaseGroup {
    databases: BTreeMap<u64, DB>,
    owner: Arc<RunningGroup>,
}

impl DatabaseGroup {
    /// Supply the complete catalog on every open. Replicated open returns
    /// before election. Check authority on a database handle before serving.
    pub fn open(group: GroupOptions, applications: Vec<ApplicationOptions>) -> Result<Self> {
        let members = group.members(applications)?;
        let configs: Vec<_> = members.iter().map(|m| (m.id, m.config.clone())).collect();
        let owner =
            Arc::new(RunningGroup::start_embedded(members, group.journal).map_err(convert)?);
        // A local group has one direct writer and no ReplicaConfig.
        if group.replication.is_none() && group.promotion != crate::PromotionLimits::default() {
            owner
                .set_promotion_limits(group.promotion)
                .map_err(convert)?;
        }
        let mut databases = BTreeMap::new();
        for (id, config) in configs {
            let node = owner.handle(id).map_err(convert)?;
            if databases.is_empty() {
                if let Some(limit) = group.checkpoint_bytes {
                    node.checkpoint_bytes_on_open(limit).map_err(convert)?;
                }
            }
            let db = DB::from_running(Owner::Group(owner.clone()), node, config, Vec::new())?;
            // Each handle checks the entire group. Wait just once on local open.
            if databases.is_empty() && group.replication.is_none() {
                db.wait_ready(TIMEOUT)?;
            }
            databases.insert(id, db);
        }
        Ok(Self { databases, owner })
    }

    /// Offline repair for dirty simulated S3 working images. Supply the
    /// existing local root, journal, and full catalog with `create` disabled.
    /// Reopen the group explicitly after a successful rebuild.
    #[cfg(feature = "s3-sim")]
    pub fn rebuild_dirty(
        group: GroupOptions,
        applications: Vec<ApplicationOptions>,
    ) -> Result<(u64, u64)> {
        if group.create {
            return Err(Error::invalid(
                "rebuild requires an existing database group",
            ));
        }
        let members = group.members(applications)?;
        RunningGroup::rebuild_dirty(members, group.journal).map_err(convert)
    }

    /// Retain the group until the last handle is dropped. Repeated lookups
    /// share transaction lanes, pending decisions and column-family identity.
    pub fn database(&self, id: u64) -> Result<DB> {
        self.databases
            .get(&id)
            .cloned()
            .ok_or_else(|| Error::invalid("unknown database ID"))
    }

    /// Replace the shared replica's limits for the entire group.
    pub fn set_promotion_limits(&self, limits: crate::PromotionLimits) -> Result<()> {
        self.owner.set_promotion_limits(limits).map_err(convert)
    }

    /// Checkpoint all applications at a common journal (index, term).
    pub fn checkpoint(&self) -> Result<(u64, u64)> {
        self.owner.checkpoint().map_err(convert)
    }
    /// A setting change applies to all member databases.
    pub fn set_checkpoint_bytes(&self, limit: u64) -> Result<()> {
        self.databases.values().next().expect("nonempty group").set_checkpoint_bytes(limit)
    }
}
