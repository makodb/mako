//! Per-engine server parameters. Read a request's disk policy once before
//! building its plan so that an existing cursor keeps its original policy.
use crate::{
    error::{Error, Result},
    request_fields::Fields,
    request_metadata,
    session_options::Options,
};
use bson::{doc, Bson, Document};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, Ordering};
use std::{sync::Arc, time::Duration};

mod log_argument;
mod verbosity;
use verbosity::Verbosity;

const CHECK_LOG: &str = "dbCheckHealthLogEveryNBatches";
const CHECK_QUEUE: &str = "dbCheckMaxRunsOnQueue";
const CHECK_RATE: &str = "maxDbCheckMBperSec";
const DISK: &str = "allowDiskUseByDefault";
const FCV: &str = "featureCompatibilityVersion";
const FUSION_BASIC: &str = "featureFlagRankFusionBasic";
const FUSION_FULL: &str = "featureFlagRankFusionFull";
const LOG_LEVEL: &str = "logLevel";
const COMPONENTS: &str = "logComponentVerbosity";
const NO_TABLE_SCAN: &str = "notablescan";
const LIFETIME: &str = "transactionLifetimeLimitSeconds";
pub(crate) const HISTORY: &str = "minSnapshotHistoryWindowInSeconds";
pub(crate) const SHARDED_HISTORY: &str =
    "minSnapshotHistoryWindowInSeconds requires a single database or replica set";
const DRIFT: &str = "maxAcceptableLogicalClockDriftSecs";
const PROMOTION_BYTES: &str = "makoRaftPromotionMaxBytes";
const PROMOTION_ENTRIES: &str = "makoRaftPromotionMaxEntries";
const INTERVAL: &str = "periodicNoopIntervalSecs";
const NOOPS: &str = "writePeriodicNoops";
const RESHARD_MIN: &str = "reshardingMinimumOperationDurationMillis";
const ORPHAN_DELAY: &str = "orphanCleanupDelaySecs";
const RESHARD_DELAY: &str = "reshardingDelayBeforeRemainingOperationTimeQueryMillis";
const TTL_DOCS: &str = "ttlIndexDeleteTargetDocs";
const TTL_TIME: &str = "ttlIndexDeleteTargetTimeMS";
const TTL_BATCH: &str = "ttlMonitorBatchDeletes";
const TTL_ENABLED: &str = "ttlMonitorEnabled";
const TTL_SLEEP: &str = "ttlMonitorSleepSecs";
const TTL_SUBPASS: &str = "ttlMonitorSubPassTargetSecs";
const SAMPLE_REFRESH: &str = "queryAnalysisSamplerConfigurationRefreshSecs";
const SAMPLE_WRITE: &str = "queryAnalysisWriterIntervalSecs";
const SAMPLE_TTL: &str = "queryAnalysisSampleExpirationSecs";

#[derive(Clone, Copy)]
pub(crate) struct TtlPolicy {
    pub batch: bool,
    pub documents: usize,
    pub time: Duration,
    pub subpass: Duration,
}

pub(crate) struct Limits {
    promotion: std::sync::Mutex<raft_host::PromotionLimits>,
    verbosity: Verbosity,
    no_table_scan: AtomicBool,
    fusion_basic: AtomicBool,
    fusion_full: AtomicBool,
    check_log: AtomicI32,
    check_queue: AtomicI32,
    check_rate: AtomicI32,
    lifetime: AtomicI32,
    history: AtomicI32,
    drift: AtomicI64,
    interval: AtomicI32,
    noops: AtomicBool,
    reshard_min: AtomicI32,
    reshard_delay: AtomicI32,
    orphan_delay: AtomicI32,
    ttl_documents: AtomicI32,
    ttl_time: AtomicI32,
    ttl_batch: AtomicBool,
    ttl_enabled: AtomicBool,
    ttl_sleep: AtomicI32,
    ttl_subpass: AtomicI32,
    sample_refresh: AtomicI32,
    sample_write: AtomicI32,
    sample_ttl: AtomicI32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            promotion: Default::default(),
            verbosity: Verbosity::default(),
            no_table_scan: AtomicBool::new(false),
            fusion_basic: AtomicBool::new(false),
            fusion_full: AtomicBool::new(false),
            check_log: AtomicI32::new(25),
            check_queue: AtomicI32::new(5),
            check_rate: AtomicI32::new(1),
            lifetime: AtomicI32::new(60),
            history: AtomicI32::new(300),
            drift: AtomicI64::new(31_536_000),
            interval: AtomicI32::new(10),
            noops: AtomicBool::new(true),
            reshard_min: AtomicI32::new(300_000),
            reshard_delay: AtomicI32::new(30_000),
            orphan_delay: AtomicI32::new(900),
            ttl_documents: AtomicI32::new(50_000),
            ttl_time: AtomicI32::new(1000),
            ttl_batch: AtomicBool::new(true),
            ttl_enabled: AtomicBool::new(true),
            ttl_sleep: AtomicI32::new(60),
            sample_refresh: AtomicI32::new(10),
            sample_write: AtomicI32::new(90),
            sample_ttl: AtomicI32::new(7 * 24 * 3600),
            ttl_subpass: AtomicI32::new(60),
        }
    }
}

impl Limits {
    pub(crate) fn promotion(&self) -> raft_host::PromotionLimits {
        *self.promotion.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn update_promotion(
        &self,
        name: &str,
        count: i64,
        store: Option<&crate::storage::Store>,
    ) -> Result<i64> {
        let value = u64::try_from(count)
            .map_err(|_| Error::bad_value(format!("{name} must be nonnegative")))?;
        // Serialize partial updates so a concurrent setter cannot restore
        // the other limit from an old observation.
        let mut current = self.promotion.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = *current;
        let field = match name {
            PROMOTION_BYTES => &mut next.max_bytes,
            PROMOTION_ENTRIES => &mut next.max_entries,
            _ => unreachable!(),
        };
        let previous = std::mem::replace(field, value);
        if let Some(group) = store.and_then(crate::storage::Store::group) {
            group.set_promotion_limits(next)?;
        }
        *current = next;
        Ok(previous as i64)
    }

    pub(crate) fn no_table_scan(&self) -> bool {
        self.no_table_scan.load(Ordering::Relaxed)
    }

    pub(crate) fn check_log_interval(&self) -> usize {
        self.check_log.load(Ordering::Relaxed) as usize
    }
    pub(crate) fn check_queue_size(&self) -> usize {
        self.check_queue.load(Ordering::Relaxed) as usize
    }
    pub(crate) fn check_bytes_per_sec(&self) -> u64 {
        self.check_rate.load(Ordering::Relaxed) as u64 * 1024 * 1024
    }
    pub(crate) fn ttl_interval(&self) -> Duration {
        Duration::from_secs(self.ttl_sleep.load(Ordering::Relaxed) as u64)
    }
    pub(crate) fn sample_intervals(&self) -> (Duration, Duration) {
        let seconds = |p: &AtomicI32| Duration::from_secs(p.load(Ordering::Relaxed) as u64);
        (seconds(&self.sample_refresh), seconds(&self.sample_write))
    }
    pub(crate) fn sample_lifetime_ms(&self) -> i64 {
        i64::from(self.sample_ttl.load(Ordering::Relaxed)) * 1000
    }
    pub(crate) fn ttl_enabled(&self) -> bool {
        self.ttl_enabled.load(Ordering::Relaxed)
    }
    pub(crate) fn ttl_policy(&self) -> TtlPolicy {
        TtlPolicy {
            batch: self.ttl_batch.load(Ordering::Relaxed),
            documents: self.ttl_documents.load(Ordering::Relaxed) as usize,
            time: Duration::from_millis(self.ttl_time.load(Ordering::Relaxed) as u64),
            subpass: Duration::from_secs(self.ttl_subpass.load(Ordering::Relaxed) as u64),
        }
    }
    pub(crate) fn clock_drift(&self) -> i64 {
        self.drift.load(Ordering::Relaxed)
    }
    pub(crate) fn noop_interval(&self) -> Option<Duration> {
        self.noops
            .load(Ordering::Relaxed)
            .then(|| Duration::from_secs(self.interval.load(Ordering::Relaxed) as u64))
    }
    pub(crate) fn lifetime(&self) -> Duration {
        Duration::from_secs(self.lifetime.load(Ordering::Relaxed) as u64)
    }
    pub(crate) fn window(&self) -> Duration {
        Duration::from_secs(self.history.load(Ordering::Relaxed) as u64)
    }
    pub(crate) fn reshard_millis(&self) -> i64 {
        // The only recipient in this topology is already caught up. The
        // first check and the minimum duration both have to elapse.
        i64::from(
            self.reshard_min
                .load(Ordering::Relaxed)
                .max(self.reshard_delay.load(Ordering::Relaxed)),
        )
    }
    pub(crate) fn orphan_delay_millis(&self) -> i64 {
        i64::from(self.orphan_delay.load(Ordering::Relaxed)) * 1_000
    }
    fn field(&self, name: &str) -> (&AtomicI32, i32) {
        match name {
            CHECK_LOG => (&self.check_log, 1),
            CHECK_QUEUE => (&self.check_queue, 1),
            CHECK_RATE => (&self.check_rate, 0),
            LIFETIME => (&self.lifetime, 1),
            HISTORY => (&self.history, 0),
            INTERVAL => (&self.interval, 1),
            RESHARD_MIN => (&self.reshard_min, 0),
            RESHARD_DELAY => (&self.reshard_delay, 0),
            ORPHAN_DELAY => (&self.orphan_delay, 0),
            TTL_DOCS => (&self.ttl_documents, 0),
            TTL_TIME => (&self.ttl_time, 0),
            TTL_SUBPASS => (&self.ttl_subpass, 0),
            TTL_SLEEP => (&self.ttl_sleep, 1),
            SAMPLE_REFRESH => (&self.sample_refresh, 1),
            SAMPLE_WRITE => (&self.sample_write, 1),
            SAMPLE_TTL => (&self.sample_ttl, 1),
            _ => unreachable!(),
        }
    }
    fn update(&self, name: &str, count: i32) -> Result<i32> {
        let (field, min) = self.field(name);
        if name == TTL_SLEEP && count < min {
            return Err(Error::bad_value(format!(
                "Invalid value for parameter {name}: {count} is not greater than 0"
            )));
        }
        if count < min {
            return Err(Error::bad_value(format!(
                "Invalid value for parameter {name}: {count} is not greater than or equal to {min}"
            )));
        }
        let max = match name {
            CHECK_LOG => 10_000,
            CHECK_QUEUE => 100,
            _ => i32::MAX,
        };
        if count > max {
            return Err(Error::bad_value(format!(
                "Invalid value for parameter {name}: {count} is not less than or equal to {max}"
            )));
        }
        Ok(field.swap(count, Ordering::Relaxed))
    }
    fn switch(&self, name: &str) -> Option<&AtomicBool> {
        match name {
            FUSION_BASIC => Some(&self.fusion_basic),
            FUSION_FULL => Some(&self.fusion_full),
            NO_TABLE_SCAN => Some(&self.no_table_scan),
            NOOPS => Some(&self.noops),
            TTL_BATCH => Some(&self.ttl_batch),
            TTL_ENABLED => Some(&self.ttl_enabled),
            _ => None,
        }
    }

    pub(crate) fn startup(&self, name: &str, value: &str) -> std::result::Result<bool, String> {
        if matches!(name, PROMOTION_BYTES | PROMOTION_ENTRIES) {
            let count = value
                .parse()
                .map_err(|_| format!("{name} must be an integer"))?;
            self.update_promotion(name, count, None)
                .map_err(|e| String::from_utf8_lossy(&e.message).into_owned())?;
            return Ok(true);
        }
        if name == COMPONENTS {
            let patch = log_argument::parse(value)?;
            self.verbosity
                .set(&Bson::Document(patch))
                .map_err(|e| String::from_utf8_lossy(&e.message).into_owned())?;
            return Ok(true);
        }
        if name == LOG_LEVEL {
            let level = value
                .parse::<i32>()
                .map_err(|_| "logLevel must be an integer")?;
            self.verbosity
                .set_root(&Bson::Int32(level))
                .map_err(|e| String::from_utf8_lossy(&e.message).into_owned())?;
            return Ok(true);
        }
        if let Some(flag) = self.switch(name) {
            let enabled = match value {
                "true" | "1" => true,
                "false" | "0" => false,
                _ => return Err(format!("{name} must be boolean")),
            };
            flag.store(enabled, Ordering::Relaxed);
            return Ok(true);
        }
        if name == DRIFT {
            let seconds = value
                .parse::<i64>()
                .ok()
                .filter(|v| *v > 0)
                .ok_or_else(|| format!("{name} must be a positive integer"))?;
            self.drift.store(seconds, Ordering::Relaxed);
            return Ok(true);
        }
        if !matches!(
            name,
            LIFETIME
                | HISTORY
                | CHECK_LOG
                | CHECK_QUEUE
                | CHECK_RATE
                | INTERVAL
                | ORPHAN_DELAY
                | RESHARD_MIN
                | RESHARD_DELAY
                | TTL_DOCS
                | TTL_TIME
                | TTL_SLEEP
                | TTL_SUBPASS
                | SAMPLE_REFRESH
                | SAMPLE_WRITE
                | SAMPLE_TTL
        ) {
            return Ok(false);
        }
        let count = value
            .parse::<i32>()
            .map_err(|_| format!("{name} must be an integer"))?;
        self.update(name, count)
            .map_err(|e| String::from_utf8_lossy(&e.message).into_owned())?;
        Ok(true)
    }
}

pub(crate) fn integer(name: &str, value: &Bson) -> Result<i32> {
    let problem = |text: &str| Error::bad_value(format!("Failed validating {name}: {text}"));
    let nonfinite = || problem("Unable to coerce NaN/Inf to integral type");
    let bounds = || problem("Out of bounds coercing to integral value");
    match value {
        Bson::Boolean(b) => return Ok(i32::from(*b)),
        Bson::Double(d) if !d.is_finite() => return Err(nonfinite()),
        Bson::Double(d) if *d < f64::from(i32::MIN) || *d > f64::from(i32::MAX) => {
            return Err(bounds())
        }
        Bson::Decimal128(d) if (u128::from_le_bytes(d.bytes()) >> 122 & 31) >= 30 => {
            return Err(nonfinite())
        }
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => (),
        _ => return Err(problem("Unable to coerce value to integral type")),
    }
    crate::key::numeric_truncated_integer(value)?
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(bounds)
}

const NAMES: [&str; 40] = [
    DISK,
    "authenticationMechanisms",
    CHECK_LOG,
    CHECK_QUEUE,
    "disableLogicalSessionCacheRefresh",
    "enableLocalhostAuthBypass",
    "enableTestCommands",
    FCV,
    FUSION_BASIC,
    FUSION_FULL,
    "localLogicalSessionTimeoutMinutes",
    COMPONENTS,
    LOG_LEVEL,
    "logicalSessionRefreshMillis",
    PROMOTION_BYTES,
    PROMOTION_ENTRIES,
    DRIFT,
    CHECK_RATE,
    "maxSessions",
    HISTORY,
    NO_TABLE_SCAN,
    INTERVAL,
    ORPHAN_DELAY,
    RESHARD_DELAY,
    RESHARD_MIN,
    SAMPLE_TTL,
    SAMPLE_REFRESH,
    SAMPLE_WRITE,
    "scramIterationCount",
    "scramSHA256IterationCount",
    "sslMode",
    "tlsMode",
    LIFETIME,
    TTL_DOCS,
    TTL_TIME,
    TTL_BATCH,
    TTL_ENABLED,
    TTL_SLEEP,
    TTL_SUBPASS,
    NOOPS,
];

fn available(name: &str, routed: bool) -> bool {
    !routed
        || !matches!(
            name,
            HISTORY
                | PROMOTION_BYTES
                | PROMOTION_ENTRIES
                | NO_TABLE_SCAN
                | CHECK_LOG
                | CHECK_QUEUE
                | CHECK_RATE
                | INTERVAL
                | LIFETIME
                | ORPHAN_DELAY
                | RESHARD_DELAY
                | RESHARD_MIN
                | TTL_DOCS
                | TTL_TIME
                | TTL_BATCH
                | TTL_ENABLED
                | TTL_SLEEP
                | TTL_SUBPASS
                | SAMPLE_WRITE
                | SAMPLE_TTL
        )
}

fn visible(name: &str) -> bool {
    available(name, crate::router::active())
}

fn runtime(name: &str) -> bool {
    matches!(
        name,
        DISK | CHECK_LOG
            | PROMOTION_BYTES
            | PROMOTION_ENTRIES
            | COMPONENTS
            | LOG_LEVEL
            | NO_TABLE_SCAN
            | CHECK_QUEUE
            | CHECK_RATE
            | HISTORY
            | LIFETIME
            | ORPHAN_DELAY
            | RESHARD_MIN
            | RESHARD_DELAY
            | TTL_DOCS
            | TTL_TIME
            | TTL_BATCH
            | TTL_ENABLED
            | TTL_SLEEP
            | TTL_SUBPASS
            | SAMPLE_REFRESH
            | SAMPLE_WRITE
            | SAMPLE_TTL
            | NOOPS
            | "scramIterationCount"
            | "scramSHA256IterationCount"
            | "sslMode"
            | "tlsMode"
    )
}

fn startup(name: &str) -> bool {
    !matches!(name, FCV | "sslMode" | "tlsMode")
}

pub(crate) fn help(name: &str) -> String {
    parameter_help(name, crate::router::active())
}

pub(crate) fn parameter_help(name: &str, routed: bool) -> String {
    let mut text = if name == "getParameter" {
        "get administrative option(s)\nexample:\n{ getParameter:1, allowDiskUseByDefault:1 }\npass a document as the value for getParameter to request options\nexample:\n{ getParameter:{showDetails: true}, allowDiskUseByDefault:1}\nsupported:\n".to_owned()
    } else {
        "set administrative option(s)\n{ setParameter:1, <param>:<value> }\nsupported:\n".to_owned()
    };
    for parameter in NAMES {
        if available(parameter, routed) && (name == "getParameter" || runtime(parameter)) {
            text.push_str(&format!("  {parameter}\n"));
        }
    }
    if name == "getParameter" {
        text.push_str(
            "{ getParameter:'*' } or { getParameter:{allParameters: true} } to get everything\n",
        );
    }
    text
}

// The embedded mongos has its own process-local knobs. In particular,
// changing writePeriodicNoops here must not pause the member's oplog.
struct RouterSettings {
    verbosity: Verbosity,
    authentication: Arc<crate::authorization::Settings>,
    tls: crate::tls::Listener,
    allow_disk: AtomicBool,
    noops: AtomicBool,
}

pub(crate) struct Parameters {
    pub limits: Arc<Limits>,
    pub(crate) store: std::sync::Weak<crate::storage::Store>,
    pub ttl: crate::storage::ttl::Metrics,
    pub authentication: std::sync::Arc<crate::authorization::Settings>,
    pub tls: crate::tls::Listener,
    pub log: Option<crate::server_admin::LogOptions>,
    pub sessions: Options,
    pub scripting: bool,
    pub startup: Option<Document>,
    allow_disk: AtomicBool,
    router: Option<Box<RouterSettings>>,
}

impl Default for Parameters {
    fn default() -> Self {
        Self::new(Options::default(), None, true)
    }
}

impl Parameters {
    pub fn new(sessions: Options, startup: Option<Document>, allow_disk: bool) -> Self {
        Self {
            tls: crate::tls::Listener::default(),
            log: None,
            limits: Arc::default(),
            store: Default::default(),
            ttl: Default::default(),
            authentication: Default::default(),
            scripting: true,
            sessions,
            startup,
            allow_disk: AtomicBool::new(allow_disk),
            router: None,
        }
    }

    pub fn enable_router(&mut self) {
        self.router = Some(Box::new(RouterSettings {
            verbosity: self.limits.verbosity.for_router(),
            authentication: Arc::new(self.authentication.for_router()),
            tls: self.tls.for_router(),
            allow_disk: AtomicBool::new(self.allow_disk.load(Ordering::Relaxed)),
            noops: AtomicBool::new(self.limits.noops.load(Ordering::Relaxed)),
        }));
    }

    fn router(&self) -> Option<&RouterSettings> {
        self.router.as_deref().filter(|_| crate::router::active())
    }

    pub fn endpoint_tls(&self) -> &crate::tls::Listener {
        self.router().map_or(&self.tls, |s| &s.tls)
    }

    pub fn endpoint_auth(&self) -> &Arc<crate::authorization::Settings> {
        self.router()
            .map_or(&self.authentication, |s| &s.authentication)
    }

    fn flag(&self, key: &str) -> &AtomicBool {
        match (key, self.router()) {
            (DISK, Some(s)) => &s.allow_disk,
            (DISK, None) => &self.allow_disk,
            (NOOPS, Some(s)) => &s.noops,
            _ => self.limits.switch(key).expect("boolean parameter"),
        }
    }

    pub fn allow_disk(&self) -> bool {
        self.flag(DISK).load(Ordering::Relaxed)
    }

    pub(crate) fn rank_fusion(&self) -> bool {
        self.limits.fusion_basic.load(Ordering::Relaxed)
            && self.limits.fusion_full.load(Ordering::Relaxed)
    }

    fn verbosity(&self) -> &Verbosity {
        self.router()
            .map_or(&self.limits.verbosity, |s| &s.verbosity)
    }

    pub(crate) fn debug_component(&self, command: &Document) -> Option<(&'static str, i32)> {
        let verbosity = self.verbosity();
        if !verbosity.debugging() {
            return None;
        }
        let (component, label) = match crate::command::command_name(command).ok()? {
            "find" | "aggregate" | "distinct" | "count" | "getMore" => ("query", "QUERY"),
            "insert" | "delete" | "update" | "findAndModify" | "bulkWrite" => ("write", "WRITE"),
            "createIndexes" | "dropIndexes" => ("index", "INDEX"),
            "commitTransaction" | "abortTransaction" => ("transaction", "TXN"),
            _ => ("command", "COMMAND"),
        };
        let level = verbosity.effective(component);
        (level > 0).then_some((label, level))
    }

    pub fn get(&self, command: &Document) -> Result<Document> {
        let selector = command.get("getParameter").expect("dispatched by name");
        let mut all = selector.as_str() == Some("*");
        let mut details = false;
        let mut set_at = None;
        if let Bson::Document(args) = selector {
            for (name, value) in args {
                match name.as_str() {
                    Some("showDetails" | "allParameters") => {
                        let flag = crate::write_concern::safe_bool(
                            &format!("getParameter.{name}"),
                            value,
                            "decimal, int, bool, long, double",
                        )?
                        .unwrap_or(false);
                        if name == "showDetails" {
                            details = flag;
                        } else {
                            all = flag;
                        }
                    }
                    Some("setAt") if matches!(value, Bson::Null | Bson::Undefined) => (),
                    Some("setAt") => {
                        let at = value.as_str().ok_or_else(|| {
                            crate::ddl_request::wrong_type("getParameter.setAt", value, "string")
                        })?;
                        set_at = match at {
                            "startup" | "runtime" => Some(at),
                            _ => return Err(Error::bad_value(format!(
                                "Enumeration value '{at}' for field 'getParameter.setAt' is not a valid value."
                            ))),
                        };
                    }
                    _ => return Err(crate::ddl_request::unknown("getParameter", name)),
                }
            }
        }
        let mut reply = Document::new();
        let verbosity = self.verbosity().snapshot();
        for name in NAMES {
            if !visible(name)
                || (!all && !command.contains_key(name))
                || (set_at == Some("runtime") && !runtime(name))
                || (set_at == Some("startup") && !startup(name))
            {
                continue;
            }
            let value = match name {
                DISK => Bson::Boolean(self.allow_disk()),
                DRIFT => Bson::Int64(self.limits.clock_drift()),
                PROMOTION_BYTES => Bson::Int64(self.limits.promotion().max_bytes as i64),
                PROMOTION_ENTRIES => Bson::Int64(self.limits.promotion().max_entries as i64),
                COMPONENTS => Bson::Document(verbosity.document()),
                LOG_LEVEL => Bson::Int32(verbosity.root),
                NO_TABLE_SCAN | NOOPS | TTL_BATCH | TTL_ENABLED => {
                    Bson::Boolean(self.flag(name).load(Ordering::Relaxed))
                }
                CHECK_LOG | CHECK_QUEUE | CHECK_RATE | HISTORY | LIFETIME | INTERVAL
                | ORPHAN_DELAY | RESHARD_MIN | RESHARD_DELAY | TTL_DOCS | TTL_TIME | TTL_SLEEP
                | TTL_SUBPASS | SAMPLE_REFRESH | SAMPLE_WRITE | SAMPLE_TTL => {
                    Bson::Int32(self.limits.field(name).0.load(Ordering::Relaxed))
                }
                FCV => Bson::Document(doc! {"version":"8.0"}),
                FUSION_BASIC | FUSION_FULL => {
                    Bson::Document(doc! {"value":self.flag(name).load(Ordering::Relaxed)})
                }
                "disableLogicalSessionCacheRefresh" => Bson::Boolean(self.sessions.disable_refresh),
                "enableTestCommands" => Bson::Boolean(self.sessions.enable_test_commands),
                "localLogicalSessionTimeoutMinutes" => Bson::Int32(self.sessions.timeout_minutes),
                "logicalSessionRefreshMillis" => {
                    Bson::Int32(self.sessions.refresh_interval.as_millis() as i32)
                }
                "maxSessions" => Bson::Int32(self.sessions.maximum as i32),
                "tlsMode" | "sslMode" => Bson::String(self.endpoint_tls().mode(name).into()),
                "authenticationMechanisms"
                | "enableLocalhostAuthBypass"
                | "scramIterationCount"
                | "scramSHA256IterationCount" => self.endpoint_auth().get(name),
                _ => unreachable!(),
            };
            if details {
                reply.insert(
                    name,
                    doc! {"value":value,"settableAtRuntime":runtime(name),"settableAtStartup":startup(name)},
                );
            } else {
                reply.insert(name, value);
            }
        }
        if reply.is_empty() {
            return Err(Error::new(72, "InvalidOptions", "no option found to get"));
        }
        reply.insert("ok", 1.0);
        Ok(reply)
    }

    pub fn set(&self, fields: &Fields<'_>) -> Result<Document> {
        // Check all names and duplicates before applying values. MongoDB
        // applies in key order and reports only the first previous value.
        let mut settings = std::collections::BTreeMap::new();
        for field in fields.0.iter().skip(1) {
            let name = &field.name;
            if name
                .as_str()
                .is_some_and(|name| request_metadata::FIELDS.contains(&name))
            {
                continue;
            }
            let Some(key) = name.as_str().filter(|key| visible(key) && runtime(key)) else {
                if name
                    .as_str()
                    .is_some_and(|name| visible(name) && NAMES.contains(&name))
                {
                    return Err(Error::new(
                        20,
                        "IllegalOperation",
                        format!("not allowed to change [{name}] at runtime"),
                    ));
                }
                return Err(Error::new(
                    72, "InvalidOptions",
                    format!("attempted to set unrecognized parameter [{name}], use help:true to see options "),
                ));
            };
            if key == HISTORY
                && self.store.upgrade().is_some_and(|store| {
                    store
                        .replica
                        .get()
                        .is_some_and(|node| node.shard_peer.is_some())
                })
            {
                return Err(Error::new(72, "InvalidOptions", SHARDED_HISTORY));
            }
            if let Some(old) = settings.insert(key, field.value.as_ref()) {
                let mut message = format!(
                    "attempted to set parameter [{name}] twice in the same setParameter command, once to value: ["
                ).into_bytes();
                crate::bson_diagnostic::value(&mut message, old)?;
                message.extend_from_slice(b"], and once to value: [");
                crate::bson_diagnostic::value(&mut message, &field.value)?;
                message.push(b']');
                return Err(Error::from_bytes(72, "InvalidOptions", message));
            }
        }
        let mut first = None;
        for (key, value) in settings {
            let result = match key {
                PROMOTION_BYTES | PROMOTION_ENTRIES => {
                    let count = match value {
                        Bson::Int32(n) => i64::from(*n),
                        Bson::Int64(n) => *n,
                        _ => return Err(Error::bad_value(format!("{key} must be an integer"))),
                    };
                    let old = self.limits.update_promotion(
                        key,
                        count,
                        self.store.upgrade().as_deref(),
                    )?;
                    doc! {"was":old,"ok":1.0}
                }
                CHECK_LOG | CHECK_QUEUE | CHECK_RATE | HISTORY | LIFETIME | ORPHAN_DELAY
                | RESHARD_MIN | RESHARD_DELAY | TTL_DOCS | TTL_TIME | TTL_SLEEP | TTL_SUBPASS
                | SAMPLE_REFRESH | SAMPLE_WRITE | SAMPLE_TTL => {
                    let count = integer(key, value)?;
                    let old = self.limits.update(key, count)?;
                    doc! {"was":old,"ok":1.0}
                }
                COMPONENTS => {
                    let old = self.verbosity().set(value)?;
                    doc! {"was":old,"ok":1.0}
                }
                LOG_LEVEL => {
                    let old = self.verbosity().set_root(value)?;
                    doc! {"was":old,"ok":1.0}
                }
                DISK | NO_TABLE_SCAN | NOOPS | TTL_BATCH | TTL_ENABLED => {
                    let enabled = crate::operation_command::truthy(value)?;
                    let previous = self.flag(key).swap(enabled, Ordering::Relaxed);
                    doc! {"was":previous,"ok":1.0}
                }
                "scramIterationCount" | "scramSHA256IterationCount" => {
                    self.endpoint_auth().set(key, value)?
                }
                "sslMode" | "tlsMode" => self.endpoint_tls().set(key, value)?,
                _ => unreachable!(),
            };
            first.get_or_insert(result);
        }
        first.ok_or_else(|| {
            Error::new(
                72,
                "InvalidOptions",
                "no option found to set, use help:true to see options ",
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        document::{Context, Engine},
        startup::Startup,
        storage::Store,
    };

    #[test]
    fn orphan_delay_is_local_to_the_member_and_measured_in_seconds() {
        let limits = Limits::default();
        assert_eq!(limits.orphan_delay_millis(), 900_000);
        assert!(available(ORPHAN_DELAY, false));
        assert!(!available(ORPHAN_DELAY, true));
        assert!(limits.startup(ORPHAN_DELAY, "15").unwrap());
        assert_eq!(limits.orphan_delay_millis(), 15_000);
        assert!(limits.startup(ORPHAN_DELAY, "-1").is_err());
        assert_eq!(limits.update(ORPHAN_DELAY, 240).unwrap(), 15);
        assert_eq!(limits.orphan_delay_millis(), 240_000);
    }

    #[test]
    fn verbosity_is_bounded_and_router_local() {
        let mut parameters = Parameters::default();
        let limits = &parameters.limits;
        assert!(limits.startup(LOG_LEVEL, "2").unwrap());
        assert!(limits.startup(LOG_LEVEL, "-1").is_err());
        assert!(limits.startup(LOG_LEVEL, "6").is_err());
        assert_eq!(parameters.verbosity().snapshot().root, 2);
        parameters.enable_router();
        {
            let _routed = crate::router::Scope::enter(crate::router::Endpoint::FirstRouter);
            let set = |n| doc! {"setParameter":1, "logLevel":n};
            parameters.set(&Fields::borrowed(&set(5))).unwrap();
            assert!(parameters.set(&Fields::borrowed(&set(6))).is_err());
            assert_eq!(parameters.verbosity().snapshot().root, 5);
            assert!(!visible(NO_TABLE_SCAN));
        }
        assert_eq!(parameters.verbosity().snapshot().root, 2);
        assert!(visible(NO_TABLE_SCAN));
    }

    #[test]
    fn debugging_logs_only_static_outcomes_for_the_selected_component() {
        let mut context = Context::new(Engine::new(Store::in_memory().unwrap())).unwrap();
        let mut execute = |command: Document| context.execute(&command, 1);
        let set = |v| doc! {"setParameter":1,"logComponentVerbosity":{"query":v},"$db":"admin"};
        let find =
            doc! {"find":"private-collection","filter":{"private-payload":1},"$db":"private-db"};
        let invalid = doc! {"find":"private-collection","filter":true,"$db":"private-db"};
        let read = doc! {"getLog":"global","$db":"admin"};
        assert_eq!(execute(set(2)).get_f64("ok"), Ok(1.0));
        assert_eq!(execute(find.clone()).get_f64("ok"), Ok(1.0));
        assert_eq!(execute(invalid).get_f64("ok"), Ok(0.0));
        let logs = execute(read.clone());
        let entries = logs.get_array("log").unwrap();
        assert_eq!(entries.len(), 2);
        for (entry, message) in entries.iter().zip(["Command completed", "Command failed"]) {
            let line = entry.as_str().unwrap();
            assert!(line.contains(message));
            assert!(line.contains(r#""s":"D2""#));
            assert!(line.contains(r#""c":"QUERY""#));
            assert!(!line.contains("private-"));
        }
        assert_eq!(execute(set(-1)).get_f64("ok"), Ok(1.0));
        assert_eq!(execute(find).get_f64("ok"), Ok(1.0));
        assert_eq!(execute(read).get_array("log"), Ok(entries));
    }

    #[test]
    fn startup_components_share_runtime_validation_and_inheritance() {
        let limits = Limits::default();
        let input = r#" { command: 3, "storage": { 'journal': {verbosity: 1}, verbosity:2 } } "#;
        assert!(limits.startup(COMPONENTS, input).unwrap());
        assert_eq!(limits.verbosity.effective("command"), 3);
        assert_eq!(limits.verbosity.effective("storage.journal"), 1);
        assert_eq!(limits.verbosity.effective("storage.recovery"), 2);
        assert!(limits
            .startup(COMPONENTS, "{ storage: { journal: -1 } }")
            .unwrap());
        assert_eq!(limits.verbosity.effective("storage.journal"), 2);
        let before = limits.verbosity.snapshot().document();
        for invalid in [
            "command: 4",
            "{command: 5} trailing",
            "{command: 7}",
            "{command:}",
            "{command: 4, command: 1}",
            "{command: 4, storage: {journal: 5}",
            "{command: 4, storage: {journal: {verbosity: {}}}}",
            "{query: true}",
            "{query: 1.2}",
            "{query: fn()}",
            "{nested: 2}",
            "{query: -2147483649}",
            "{query: 1,}",
            "{'command: 5}",
            "{verbosity: -1}",
            "{\"\":3}",
        ] {
            assert!(limits.startup(COMPONENTS, invalid).is_err(), "{invalid}");
            assert_eq!(limits.verbosity.snapshot().document(), before);
        }
    }

    #[test]
    fn startup_scan_policy_is_per_engine() {
        let limits = Limits::default();
        assert!(limits.startup(NO_TABLE_SCAN, "true").unwrap());
        assert!(limits.no_table_scan());
        assert!(limits.startup(NO_TABLE_SCAN, "invalid").is_err());
        assert!(limits.no_table_scan());
        assert!(!Limits::default().no_table_scan());
    }

    #[test]
    fn scan_policy_is_checked_on_cursor_open_after_selecting_indexes() {
        let engine = Engine::new(Store::in_memory().unwrap());
        let mut context = Context::new(engine).unwrap();
        let mut command = |mut cmd: Document| {
            if !cmd.contains_key("$db") {
                cmd.insert("$db", "settings");
            }
            context.execute(&cmd, 1)
        };
        assert_eq!(
            command(doc! {"insert":"items","documents":[{"_id":1,"v":1}]}).get_f64("ok"),
            Ok(1.0)
        );
        let query = doc! {"find":"items","filter":{"v":1},"batchSize":0};
        assert_eq!(
            command(doc! {"find":"items","filter":{"v":1}}).get_f64("ok"),
            Ok(1.0)
        );
        let set = doc! {"setParameter":1,"notablescan":true,"$db":"admin"};
        assert_eq!(command(set).get_f64("ok"), Ok(1.0));
        let blocked = command(query.clone());
        assert_eq!(blocked.get_f64("ok"), Ok(0.0));
        assert!(!blocked.contains_key("cursor"));
        let create = doc! {"createIndexes":"items","indexes":[{"name":"v_1","key":{"v":1}}]};
        assert_eq!(command(create).get_f64("ok"), Ok(1.0));
        assert_eq!(command(query).get_f64("ok"), Ok(1.0));
        let capped = doc! {"create":"events","capped":true,"size":4096};
        assert_eq!(command(capped).get_f64("ok"), Ok(1.0));
        let filtered = doc! {"find":"events","filter":{"v":1}};
        assert_eq!(command(filtered).get_f64("ok"), Ok(1.0));
    }

    #[test]
    fn rank_fusion_is_checked_before_parsing_the_stage_and_is_engine_local() {
        for enabled in [false, true, false] {
            let mut args = vec!["mako-mongodb", "--dbpath", "data"];
            if enabled {
                args.extend([
                    "--setParameter",
                    "featureFlagRankFusionBasic=true",
                    "--setParameter",
                    "featureFlagRankFusionFull=true",
                ]);
            }
            let startup = Startup::parse(args.into_iter().map(str::to_owned).collect())
                .unwrap()
                .unwrap();
            let engine = Engine::with_startup(Store::in_memory().unwrap(), startup);
            let mut client = Context::new(engine).unwrap();
            let flags = client.execute(
                &doc! {
                    "getParameter":1, FUSION_BASIC:1, FUSION_FULL:1, "$db":"admin"
                },
                7,
            );
            for name in [FUSION_BASIC, FUSION_FULL] {
                assert_eq!(
                    flags.get_document(name).unwrap().get_bool("value"),
                    Ok(enabled)
                );
            }
            let mut aggregate = |stage: Document| {
                let cmd =
                    doc! {"aggregate":"books", "pipeline":[stage], "cursor":{}, "$db":"catalogue"};
                client.execute(&cmd, 7)
            };
            let malformed = aggregate(doc! {"$rankFusion":{"unrecognized":71}});
            assert_eq!(malformed.get_i32("code"), Ok(if enabled { 2 } else { 224 }));
            let valid = aggregate(doc! {"$rankFusion":{"input":{"pipelines":{
                "recent":[{"$sort":{"published":-1}}]
            }}}});
            if enabled {
                assert_eq!(valid.get_f64("ok"), Ok(1.0), "{valid:?}");
            } else {
                assert_eq!(valid.get_i32("code"), Ok(224));
                assert!(!valid.contains_key("cursor"));
            }
        }
    }

    #[test]
    fn server_parameters_are_shared_by_clients_and_isolated_by_engine() {
        let args = [
            "mako-mongodb",
            "--dbpath",
            "data",
            "--setParameter",
            "allowDiskUseByDefault=false",
        ];
        let startup = Startup::parse(args.map(str::to_owned).to_vec())
            .unwrap()
            .unwrap();
        let engine = Engine::with_startup(Store::in_memory().unwrap(), startup);
        let mut reader = Context::new(engine.clone()).unwrap();
        let get = doc! {"getParameter":1,"allowDiskUseByDefault":1,"$db":"admin"};
        let set = doc! {"setParameter":1,"allowDiskUseByDefault":true,"$db":"admin"};
        assert_eq!(reader.execute(&get, 1).get_bool(DISK), Ok(false));
        // Each connection owns a storage worker on its own thread.
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut separate = Context::new(Engine::new(Store::in_memory().unwrap())).unwrap();
                assert_eq!(separate.execute(&get, 2).get_bool(DISK), Ok(true));
            });
            scope.spawn(|| {
                let mut writer = Context::new(engine).unwrap();
                assert_eq!(writer.execute(&set, 3).get_bool("was"), Ok(false));
            });
        });
        assert_eq!(reader.execute(&get, 1).get_bool(DISK), Ok(true));
        let startup = reader.execute(&doc! {"getCmdLineOpts":1,"$db":"admin"}, 1);
        let parsed = startup.get_document("parsed").unwrap();
        assert_eq!(
            parsed.get_document("setParameter").unwrap().get_str(DISK),
            Ok("false")
        );
        assert_eq!(crate::command::execute(&set, 1).get_f64("ok"), Ok(0.0));
    }
}
