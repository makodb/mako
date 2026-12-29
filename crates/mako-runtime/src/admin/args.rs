use clap::{Args, Parser, Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};
use std::{fmt, path::PathBuf, str::FromStr};

#[derive(Clone, Debug, Copy, ValueEnum, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Table,
    Json,
    Jsonl,
    Csv,
    Tsv,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Id {
    pub client: u64,
    pub sequence: u64,
}
impl FromStr for Id {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        let (client, sequence) = text
            .split_once(':')
            .ok_or("request ID must be CLIENT:SEQUENCE")?;
        Ok(Self {
            client: client.parse().map_err(|_| "invalid client ID")?,
            sequence: sequence.parse().map_err(|_| "invalid sequence")?,
        })
    }
}
impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.client, self.sequence)
    }
}
impl Id {
    pub fn nonce(self) -> mako_sharding::types::TxnId {
        mako_sharding::types::TxnId {
            client: self.client,
            sequence: self.sequence,
        }
    }
}

/// Inspect and administer Mako's manager daemon and data shards.
#[derive(Clone, Debug, Parser)]
#[command(
    name = "mako_admin",
    args_override_self = true,
    version,
    disable_help_subcommand = false,
    after_help = "Connection options also accept MAKO_ENDPOINTS, MAKO_CLUSTER, MAKO_TIMEOUT_MS, MAKO_ADMIN_CONFIG and MAKO_CONTEXT.\nRun without a command for a shell, or use -c COMMAND / -f FILE. Mutations require stable request IDs; retry the same saved request after an uncertain result.\nExit codes: 0 success, 1 local I/O, 2 usage/configuration, 3 connection/deadline, 4 rejected/aborted, 5 uncertain mutation, 6 unhealthy/pending, 130 interrupted."
)]
pub struct Cli {
    /// Manager endpoints, repeated or comma-separated
    #[arg(
        short = 'e',
        long = "endpoint",
        global = true,
        env = "MAKO_ENDPOINTS",
        value_delimiter = ','
    )]
    pub endpoints: Vec<String>,
    #[arg(long, global = true, env = "MAKO_CLUSTER")]
    pub cluster: Option<String>,
    /// JSON connection-profile file
    #[arg(long, global = true, env = "MAKO_ADMIN_CONFIG")]
    pub config: Option<PathBuf>,
    #[arg(long, global = true, env = "MAKO_CONTEXT")]
    pub context: Option<String>,
    /// Total budget per command, including endpoint failover and --wait
    #[arg(long, global = true, env = "MAKO_TIMEOUT_MS", value_parser = clap::value_parser!(u64).range(1..=3_600_000))]
    pub timeout_ms: Option<u64>,
    #[arg(long, global = true, value_enum)]
    pub format: Option<Format>,
    /// Write results to a new file instead of stdout; never overwrites existing files
    #[arg(short, long, global = true)]
    pub output: Option<PathBuf>,
    #[arg(long, global = true)]
    pub timing: bool,
    /// Repeat a read-only command at this interval
    #[arg(long, global = true, value_parser = clap::value_parser!(u64).range(50..=3_600_000))]
    pub watch_ms: Option<u64>,
    /// Stop watch after this many observations
    #[arg(long, global = true, requires = "watch_ms", value_parser = clap::value_parser!(u32).range(1..=1_000_000))]
    pub count: Option<u32>,
    /// Describe the exact request without sending a mutation
    #[arg(long, global = true, conflicts_with = "wait")]
    pub dry_run: bool,
    /// Wait for the durable operation to finish, within --timeout-ms
    #[arg(long, global = true)]
    pub wait: bool,
    /// Save the exact request before submission; never overwrites an existing file
    #[arg(long, global = true)]
    pub request_out: Option<PathBuf>,
    /// Execute a quoted command; may be repeated
    #[arg(short = 'c', long = "command", allow_hyphen_values = true)]
    pub commands: Vec<String>,
    /// Read one command per line; - means stdin
    #[arg(short = 'f', long = "file", conflicts_with = "commands")]
    pub file: Option<PathBuf>,
    /// Continue a script after errors; its final status remains nonzero
    #[arg(long)]
    pub keep_going: bool,
    /// Optional persistent interactive history; otherwise history is memory-only
    #[arg(long)]
    pub history_file: Option<PathBuf>,
    #[command(subcommand)]
    pub action: Option<Command>,
}
#[derive(Clone, Debug, Subcommand)]
pub enum Command {
    /// Inspect every configured manager endpoint, including followers
    Status,
    /// Inspect local control queue and request counters on every manager
    Metrics,
    /// Require live manager endpoints and an authoritative manager
    Health {
        #[arg(long)]
        shards: bool,
    },
    /// Check manager authority, data-shard availability and routing ownership
    Check,
    /// Collect a JSON-compatible report of manager, registry, catalog and routing
    Diagnostics,
    #[command(subcommand)]
    Cluster(Cluster),
    #[command(subcommand)]
    Table(Table),
    #[command(subcommand)]
    Route(Route),
    #[command(subcommand)]
    Shard(Shard),
    #[command(subcommand)]
    Replica(Replica),
    #[command(subcommand)]
    Migration(Migration),
    #[command(subcommand)]
    Request(Request),
    #[command(subcommand)]
    Checkpoint(Checkpoint),
    /// Inspect or change retained row history on a data shard
    #[command(subcommand)]
    History(History),
    #[command(subcommand)]
    Config(Config),
    /// Generate shell completion scripts
    Completion { shell: clap_complete::Shell },
    /// Start an interactive shell, or read commands from redirected stdin
    Shell,
}
#[derive(Clone, Debug, Subcommand)]
pub enum Cluster {
    Manifest,
    Capabilities,
}
#[derive(Clone, Debug, Subcommand)]
pub enum Table {
    List,
    Show { name: String },
}
#[derive(Clone, Debug, Subcommand)]
pub enum Route {
    List {
        #[arg(long)]
        table: Option<String>,
    },
    /// Look up a binary routing coordinate; warehouse coordinates are four big-endian bytes
    Get { table: String, key_hex: String },
}
#[derive(Clone, Debug, Args)]
pub struct Mutation {
    #[arg(long = "request-id", id = "request_id")]
    pub id: Id,
    /// Registry CAS version; defaults to a single observed version, never rebased on retry
    #[arg(long)]
    pub expected_version: Option<u64>,
}
#[derive(Clone, Debug, Subcommand)]
pub enum Shard {
    List,
    Show {
        id: u32,
    },
    Add {
        id: u32,
        address: String,
        /// Raft group ID. Generated when replicas are given without it
        #[arg(long)]
        group: Option<u64>,
        #[arg(long = "replica")]
        replicas: Vec<String>,
        #[command(flatten)]
        mutation: Mutation,
    },
    Activate {
        id: u32,
        #[command(flatten)]
        mutation: Mutation,
    },
    Drain {
        id: u32,
        #[command(flatten)]
        mutation: Mutation,
    },
    Remove {
        id: u32,
        #[command(flatten)]
        mutation: Mutation,
    },
}
#[derive(Clone, Debug, Subcommand)]
pub enum Replica {
    List {
        owner: u32,
    },
    AddLearner {
        owner: u32,
        id: u16,
        raft: String,
        address: String,
        #[arg(long)]
        expected_index: Option<u64>,
        #[command(flatten)]
        mutation: Mutation,
    },
    /// Wait for promotion until --timeout-ms. Interrupting the wait leaves the durable intent pending.
    Promote {
        owner: u32,
        id: u16,
        #[arg(long)]
        expected_index: Option<u64>,
        #[command(flatten)]
        mutation: Mutation,
    },
    /// Withdraw a waiting promotion by its original CLIENT:SEQUENCE. Use a new request ID.
    Withdraw {
        owner: u32,
        promotion: Id,
        #[command(flatten)]
        mutation: Mutation,
    },
    Remove {
        owner: u32,
        id: u16,
        #[arg(long)]
        expected_index: Option<u64>,
        #[command(flatten)]
        mutation: Mutation,
    },
}
#[derive(Clone, Debug, Subcommand)]
pub enum Migration {
    /// Paginated, read-only history; does not acknowledge administrative replies
    List {
        #[arg(long, default_value_t = 0)]
        after: u64,
        #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u32).range(1..=1000))]
        limit: u32,
    },
    Begin {
        table: String,
        lo_hex: String,
        hi_hex: String,
        source: u32,
        destination: u32,
        #[arg(long = "request-id")]
        id: Id,
    },
    Status {
        id: Id,
    },
    /// Legacy poll records administrative delivery; use status for read-only inspection
    #[command(hide = true)]
    Poll {
        id: Id,
    },
    Abort {
        id: Id,
    },
}
#[derive(Clone, Debug, Subcommand)]
pub enum Request {
    List {
        #[arg(long)]
        pending: bool,
    },
    Show {
        id: Id,
    },
    /// Apply an exported request, or a legacy registry Change JSON file
    Apply {
        file: PathBuf,
    },
    Wait {
        id: Id,
    },
}
#[derive(Clone, Debug, Subcommand)]
pub enum History {
    /// Inspect the applied cutoff, oldest open snapshot and current limiter
    Status {
        owner: u32,
        #[arg(long)]
        address: Option<String>,
    },
    /// Send changes to the leader. Window accepts seconds or keep_all.
    Set {
        owner: u32,
        #[arg(long)]
        address: Option<String>,
        #[arg(long)]
        window: Option<crate::wire::HistoryWindow>,
        #[arg(long)]
        max_snapshot_age_seconds: Option<u64>,
    },
}
#[derive(Clone, Debug, Subcommand)]
pub enum Checkpoint {
    /// Checkpoint the manager's metadata log; this is not a portable backup
    Manager,
    /// Checkpoint a data shard; use --address to bypass registry discovery
    Shard {
        owner: u32,
        #[arg(long)]
        address: Option<String>,
    },
}
#[derive(Clone, Debug, Subcommand)]
pub enum Config {
    Show,
    List,
    Use {
        name: String,
    },
    Set {
        name: String,
        #[arg(long = "cluster-name")]
        cluster: String,
        #[arg(long = "server", required = true, value_delimiter = ',')]
        endpoints: Vec<String>,
        #[arg(long = "deadline-ms", default_value_t = 10_000, value_parser = clap::value_parser!(u64).range(1..=3_600_000))]
        timeout_ms: u64,
    },
    Remove {
        name: String,
    },
    /// Validate a manager startup configuration without starting it
    Validate {
        file: PathBuf,
    },
}
impl Command {
    pub fn read_only(&self) -> bool {
        matches!(
            self,
            Self::Status
                | Self::Metrics
                | Self::Health { .. }
                | Self::History(History::Status { .. })
                | Self::Check
                | Self::Diagnostics
                | Self::Cluster(_)
                | Self::Table(_)
                | Self::Route(_)
                | Self::Shard(Shard::List | Shard::Show { .. })
                | Self::Replica(Replica::List { .. })
                | Self::Migration(Migration::List { .. } | Migration::Status { .. })
                | Self::Request(Request::List { .. } | Request::Show { .. })
                | Self::Config(Config::Show | Config::List | Config::Validate { .. })
        )
    }
    pub fn name(&self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Metrics => "metrics",
            Self::Health { .. } => "health",
            Self::Check => "check",
            Self::Diagnostics => "diagnostics",
            Self::Cluster(_) => "cluster",
            Self::Table(_) => "table",
            Self::Route(_) => "route",
            Self::Shard(_) => "shard",
            Self::Replica(_) => "replica",
            Self::Migration(_) => "migration",
            Self::Request(_) => "request",
            Self::Checkpoint(_) => "checkpoint",
            Self::History(_) => "history",
            Self::Config(_) => "config",
            Self::Completion { .. } => "completion",
            Self::Shell => "shell",
        }
    }
}
