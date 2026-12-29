//! Read-only administrative observations. Status is local; `ready` additionally
//! requires the manager's fresh authority check. A follower snapshot is not an
//! authoritative registry or routing read.
#[cfg(feature = "logging")]
use mako_sharding::types::{Phase, Status as ControlStatus};
use serde::{Deserialize, Serialize};
pub const STATUS: u32 = 206;
pub const MIGRATIONS: u32 = 207;
pub const METRICS: u32 = 208;

/// Local counters, not a linearizable authority or transaction snapshot.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Metrics {
    pub api_version: u32,
    pub cluster: String,
    pub accepting: bool,
    pub worker_alive: bool,
    pub queue_capacity: u64,
    pub queued: u64,
    pub active: u64,
    pub accepted: u64,
    pub rejected: u64,
    pub completed: u64,
    pub failed: u64,
    pub test_hooks: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    pub api_version: u32,
    pub version: String,
    pub cluster: String,
    pub mode: String,
    pub replica_id: Option<u16>,
    pub group: Option<u64>,
    pub leader: Option<u16>,
    pub is_leader: bool,
    pub term: u64,
    pub ready: bool,
    pub healthy: bool,
    pub contact_age_ms: Option<u64>,
    pub stalled: Option<String>,
    pub uptime_ms: u64,
    pub committed_index: u64,
    pub applied_index: u64,
    pub metadata_revision: u64,
    pub registry_version: u64,
    pub shards: u32,
    pub pending_requests: u64,
    pub failure: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Page {
    pub after: u64,
    pub limit: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Migration {
    pub generation: u64,
    pub client: u64,
    pub sequence: u64,
    pub table: u64,
    pub source: u32,
    pub destination: u32,
    pub lo: Vec<u8>,
    pub hi: Option<Vec<u8>>,
    pub phase: String,
    pub outcome: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MigrationPage {
    pub migrations: Vec<Migration>,
    pub next: Option<u64>,
}
#[cfg(feature = "logging")]
impl MigrationPage {
    pub(crate) fn from_records(
        records: Vec<mako_sharding::manager::MigrationInspection>,
        more: bool,
    ) -> Result<Self, ControlStatus> {
        let mut migrations = Vec::with_capacity(records.len());
        for record in records {
            let plan =
                mako_sharding::wire::decode_plan(&record.plan, mako_sharding::registry::ID_LIMIT)?;
            migrations.push(Migration {
                generation: plan.generation,
                client: plan.nonce.client,
                sequence: plan.nonce.sequence,
                table: plan.range.table,
                source: plan.source,
                destination: plan.destination,
                lo: plan.range.lo,
                hi: plan.range.hi,
                phase: match record.phase {
                    Some(Phase::Copy) => "copy",
                    Some(Phase::Freezing) => "freezing",
                    Some(Phase::Final) => "final",
                    Some(Phase::Retiring) => "retiring",
                    Some(Phase::Committed) => "committed",
                    Some(Phase::Aborted) => "aborted",
                    None => "finished",
                }
                .into(),
                outcome: match record.committed {
                    Some(true) => "committed",
                    Some(false) => "aborted",
                    None => "pending",
                }
                .into(),
            });
        }
        Ok(Self {
            next: if more {
                migrations.last().map(|m| m.generation)
            } else {
                None
            },
            migrations,
        })
    }
}
