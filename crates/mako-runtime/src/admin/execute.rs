use super::{args::*, connection::Client, profiles, Failure};
use crate::{
    manager::{
        self, inspection,
        registry::{self, Action, Change, Promotion, Receipt, Registry},
    },
    replication::ReplicaChange,
    wire::{self, Message, Reply},
};
use mako_sharding::wire as control;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{fs, io::Write, path::Path};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Saved {
    pub schema_version: u32,
    pub cluster: String,
    pub request: Intent,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Intent {
    Registry(Change),
    MigrationBegin {
        id: Id,
        table: String,
        lo_hex: String,
        hi_hex: String,
        source: u32,
        destination: u32,
    },
    MigrationAbort {
        id: Id,
    },
}
impl Intent {
    fn id(&self) -> Id {
        match self {
            Self::Registry(c) => Id {
                client: c.client,
                sequence: c.sequence,
            },
            Self::MigrationBegin { id, .. } | Self::MigrationAbort { id } => *id,
        }
    }
}
fn value<T: Serialize>(v: T) -> Result<Value, Failure> {
    serde_json::to_value(v).map_err(|e| Failure::usage(e.to_string()))
}
fn rejected(message: impl Into<String>) -> Failure {
    Failure::new(4, "rejected", message)
}
pub fn hex(text: &str) -> Result<Vec<u8>, Failure> {
    if !text.is_ascii() || !text.len().is_multiple_of(2) || text.len() > 2048 {
        return Err(Failure::usage(
            "invalid hexadecimal coordinate (maximum 1024 bytes)",
        ));
    }
    (0..text.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&text[i..i + 2], 16)
                .map_err(|_| Failure::usage("invalid hexadecimal coordinate"))
        })
        .collect()
}
fn as_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}
fn migration_page(
    client: &Client<'_>,
    after: u64,
    limit: u32,
) -> Result<inspection::MigrationPage, Failure> {
    client.read(
        inspection::MIGRATIONS,
        wire::encode(&inspection::Page { after, limit })?,
    )
}
fn migration_status(client: &Client<'_>, id: Id) -> Result<Value, Failure> {
    let mut after = 0;
    loop {
        let page = migration_page(client, after, 1000)?;
        if let Some(m) = page
            .migrations
            .into_iter()
            .find(|m| m.client == id.client && m.sequence == id.sequence)
        {
            return value(m);
        }
        match page.next {
            Some(next) if next > after => after = next,
            _ => return Err(rejected(format!("unknown migration {id}"))),
        }
    }
}
fn wait_migration(client: &Client<'_>, id: Id, mut result: Value) -> Result<Value, Failure> {
    loop {
        match result["outcome"].as_str() {
            Some("committed") => return Ok(result),
            Some("aborted") => return Err(rejected("migration aborted").with_data(result)),
            _ => {}
        }
        client.pause().map_err(|e| pending(e, result.clone()))?;
        result = migration_status(client, id).map_err(|e| pending(e, result.clone()))?;
    }
}
fn pending(e: Failure, data: Value) -> Failure {
    if e.exit == 3 {
        Failure::new(
            6,
            "pending",
            "request remains pending; inspect or retry the same request ID",
        )
        .with_data(data)
    } else {
        e.with_data(data)
    }
}
fn wait_receipt(client: &Client<'_>, id: Id, mut receipt: Receipt) -> Result<Value, Failure> {
    let original = receipt.request.clone();
    let mut last_gap = None;
    let mut last_quorum = None;
    let mut last_phase = Promotion::None;
    let mut next_probe = std::time::Instant::now();
    while receipt.pending() {
        if let Action::Replica {
            id: owner,
            change: ReplicaChange::Promote(peer),
            ..
        } = original.action
        {
            if last_phase != receipt.promotion {
                last_phase = receipt.promotion;
                last_gap = None;
                last_quorum = None;
                if matches!(last_phase, Promotion::Proposed | Promotion::Uncertain) {
                    let _ = writeln!(std::io::stderr(),
                        "promotion {last_phase:?}, waiting for a majority of the new voters to confirm the committed configuration and the entries sent before the switch");
                }
            }
            // A status lookup needs a fresh Raft barrier. Keep time for the
            // manager receipt even during a shard election or lost reply.
            let now = std::time::Instant::now();
            if now >= next_probe {
                let budget = client.deadline.saturating_duration_since(now) / 2;
                let probe = Client {
                    deadline: now + budget.min(std::time::Duration::from_secs(1)),
                    ..*client
                };
                if let Ok(report) = probe.replicas(owner) {
                    if let Some(gap) = report.learner_status.into_iter().find(|p| p.id == peer) {
                        last_quorum = None;
                        if last_gap != Some(gap) {
                            let _ = writeln!(
                                std::io::stderr(),
                                "learner {peer} is {} entries and {}{} bytes behind (offline={}, snapshot_required={}, installing_snapshot={})",
                                gap.entries_behind, if gap.snapshot_required { "at least " } else { "" },
                                gap.bytes_behind, gap.offline, gap.snapshot_required, gap.installing_snapshot
                            );
                            last_gap = Some(gap);
                        }
                    } else {
                        last_gap = None;
                        if report.voters.iter().any(|p| p.id == peer) {
                            let quorum = registry::Quorum {
                                voters: report.voters.len(),
                                confirmed: report.membership_confirmed,
                                through: report.membership_confirmation_index,
                            };
                            if last_quorum != Some(quorum) {
                                let _ = writeln!(
                                    std::io::stderr(),
                                    "{} of {} voters confirmed the committed configuration and saved entries through log index {}",
                                    quorum.confirmed,
                                    quorum.voters,
                                    quorum.through
                                );
                                last_quorum = Some(quorum);
                            }
                        }
                    }
                }
                next_probe = now + std::time::Duration::from_millis(500);
            }
        }
        let on_error = |error| {
            let mut data = json!(receipt);
            if let Some(gap) = last_gap {
                data["learner_status"] = json!(gap);
            }
            if let Some(quorum) = last_quorum {
                data["quorum"] = json!(quorum);
            }
            if last_gap.is_some() || last_quorum.is_some() {
                data["last_observation"] = json!(true);
            }
            pending(error, data)
        };
        client.pause().map_err(on_error)?;
        let registry = client.registry().map_err(on_error)?;
        receipt = registry
            .receipts
            .get(&(id.client, id.sequence))
            .cloned()
            .ok_or_else(|| {
                Failure::unknown("durable request receipt disappeared").with_data(json!(original))
            })?;
        if receipt.request != original || receipt.version <= original.expected_version {
            return Err(
                Failure::unknown("receipt identity or version changed while waiting")
                    .with_data(json!(original)),
            );
        }
    }
    if receipt.promotion == Promotion::Withdrawn {
        return Err(
            Failure::new(4, "withdrawn", "promotion withdrawn before proposal")
                .with_data(json!(receipt)),
        );
    }
    if let Some(quorum) = receipt.quorum {
        let _ = writeln!(
            std::io::stderr(),
            "{} of {} voters confirmed the committed configuration and saved entries through log index {}",
            quorum.confirmed,
            quorum.voters,
            quorum.through
        );
    }
    value(receipt)
}
fn save_request(path: &Path, saved: &Saved) -> Result<(), Failure> {
    let bytes = serde_json::to_vec_pretty(saved).map_err(|e| Failure::usage(e.to_string()))?;
    if bytes.len() + 1 > 65_536 {
        return Err(Failure::usage(
            "saved request exceeds the 64 KiB replay limit",
        ));
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(&bytes)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    fs::File::open(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?
    .sync_all()?;
    Ok(())
}
fn submit(client: &Client<'_>, cli: &Cli, mut request: Intent) -> Result<Value, Failure> {
    if let Intent::Registry(change) = &mut request {
        change
            .action
            .normalize()
            .map_err(|e| Failure::usage(e.message))?;
    }
    let saved = Saved {
        schema_version: 1,
        cluster: client.profile.cluster.clone(),
        request,
    };
    let id = saved.request.id();
    // Validate serialization before exporting a request or opening transport.
    let (operation, payload) = match &saved.request {
        Intent::Registry(change) => (registry::CHANGE, wire::encode(change)?),
        Intent::MigrationBegin {
            id,
            table,
            lo_hex,
            hi_hex,
            source,
            destination,
        } => {
            let lo = hex(lo_hex)?;
            let hi = if hi_hex == "inf" {
                None
            } else {
                Some(hex(hi_hex)?)
            };
            if table.is_empty() || source == destination || hi.as_ref().is_some_and(|h| lo >= *h) {
                return Err(Failure::usage(
                    "migration requires a table, distinct shards and increasing bounds",
                ));
            }
            (
                control::ADMIN_BEGIN,
                control::encode_begin(&control::Begin {
                    nonce: id.nonce(),
                    table_name: table.as_bytes().to_vec(),
                    lo,
                    hi,
                    source: *source,
                    destination: *destination,
                })
                .map_err(control_error)?,
            )
        }
        Intent::MigrationAbort { id } => (
            control::ADMIN_ABORT,
            control::encode_nonce(id.nonce()).map_err(control_error)?,
        ),
    };
    if let Some(path) = &cli.request_out {
        save_request(path, &saved)?;
    }
    if cli.dry_run {
        return value(saved);
    }
    let payload = client
        .call(operation, payload, true)
        .map_err(|e| e.with_data(json!({"request_id":id.to_string(),"retry":saved})))?;
    match saved.request {
        Intent::Registry(ref expected) => {
            let receipt: Receipt = wire::decode(&payload)
                .map_err(|e| Failure::unknown(e.to_string()).with_data(json!(saved)))?;
            if receipt.request != *expected || receipt.version <= expected.expected_version {
                return Err(Failure::unknown(
                    "manager returned a receipt for another request or an invalid version",
                )
                .with_data(json!({"request_id":id.to_string(),"retry":saved})));
            }
            if cli.wait
                || matches!(
                    expected.action,
                    Action::Replica {
                        change: ReplicaChange::Promote(_),
                        ..
                    }
                )
            {
                wait_receipt(client, id, receipt)
            } else {
                value(receipt)
            }
        }
        _ => {
            let (generation, outcome) = control::decode_outcome(&payload).map_err(|s| {
                Failure::unknown(format!("invalid migration reply: {s:?}")).with_data(json!(saved))
            })?;
            let result = json!({"client":id.client,"sequence":id.sequence,"generation":generation,"outcome":match outcome {0=>"pending",1=>"committed",_=>"aborted"}});
            if cli.wait {
                wait_migration(client, id, result)
            } else if outcome == 2 && operation != control::ADMIN_ABORT {
                Err(rejected("migration aborted").with_data(result))
            } else {
                Ok(result)
            }
        }
    }
}
fn control_error(status: mako_sharding::types::Status) -> Failure {
    rejected(format!("control protocol: {status:?}"))
}
fn change(
    client: &Client<'_>,
    cli: &Cli,
    mutation: &Mutation,
    mut action: Action,
) -> Result<Value, Failure> {
    action.normalize().map_err(|e| Failure::usage(e.message))?;
    let registry = client.registry()?;
    let request = if let Some(receipt) = registry
        .receipts
        .get(&(mutation.id.client, mutation.id.sequence))
    {
        if receipt.request.action != action
            || mutation
                .expected_version
                .is_some_and(|v| v != receipt.request.expected_version)
        {
            return Err(rejected(
                "request ID already belongs to a different intent; retain its original request",
            ));
        }
        receipt.request.clone()
    } else {
        Change {
            client: mutation.id.client,
            sequence: mutation.id.sequence,
            expected_version: mutation.expected_version.unwrap_or(registry.version),
            action,
        }
    };
    submit(client, cli, Intent::Registry(request))
}
/// A retry of an accepted request finds the ID that it was given before.
fn assign_group(client: &Client<'_>, mutation: &Mutation) -> Result<u64, Failure> {
    use std::io::Read;
    let id = (mutation.id.client, mutation.id.sequence);
    if let Some(receipt) = client.registry()?.receipts.get(&id) {
        if let Action::Add { replicas: Some(set), .. } = &receipt.request.action {
            return Ok(set.group);
        }
    }
    let mut bytes = [0; 8];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|e| rejected(format!("group ID: {e}")))?;
    Ok(u64::from_ne_bytes(bytes).max(1))
}
fn replica_change(
    client: &Client<'_>,
    cli: &Cli,
    owner: u32,
    expected: Option<u64>,
    mutation: &Mutation,
    mut action: ReplicaChange,
) -> Result<Value, Failure> {
    action.normalize().map_err(|e| Failure::usage(e.message))?;
    let registry = client.registry()?;
    let expected_index = match expected {
        Some(i) => i,
        None => match registry
            .receipts
            .get(&(mutation.id.client, mutation.id.sequence))
            .map(|r| &r.request.action)
        {
            Some(Action::Replica {
                id,
                expected_index,
                change,
            }) if *id == owner && *change == action => *expected_index,
            _ => client.replicas(owner)?.index,
        },
    };
    change(
        client,
        cli,
        mutation,
        Action::Replica {
            id: owner,
            expected_index,
            change: action,
        },
    )
}
fn registry_value(registry: Registry) -> Value {
    json!({"version":registry.version,"next_id":registry.next_id,"encoded_bytes":registry.encoded_bytes().ok(),"wire_limit_bytes":registry::MAX_REGISTRY_BYTES,"retained_receipts":registry.receipts.len(),"shards":registry.shards.values().collect::<Vec<_>>(),"receipts":registry.receipts.values().collect::<Vec<_>>()})
}
fn status(client: &Client<'_>) -> Result<Value, Failure> {
    let mut endpoints = Vec::new();
    let mut failed = false;
    for endpoint in &client.profile.endpoints {
        let observation = (|| match client.direct(
            endpoint,
            Message::Manager {
                cluster: client.profile.cluster.clone(),
                operation: inspection::STATUS,
                payload: vec![],
            },
        )? {
            Reply::Migration { status: 0, payload } => {
                let status: inspection::Status = wire::decode(&payload)?;
                if status.cluster != client.profile.cluster || status.api_version != 1 {
                    return Err(Failure::new(
                        3,
                        "protocol",
                        "status cluster or API version does not match this connection",
                    ));
                }
                Ok(status)
            }
            Reply::Error(e) => Err(e.into()),
            Reply::Migration { status, .. } => Err(control_error(control::status(status))),
            _ => Err(Failure::new(3, "protocol", "unexpected status reply")),
        })();
        match observation {
            Ok(s) => {
                let mut v = value(s)?;
                v["endpoint"] = json!(endpoint);
                endpoints.push(v);
            }
            Err(e) => {
                failed = true;
                endpoints.push(
                    json!({"endpoint":endpoint,"ready":false,"healthy":false,"error":e.message}),
                );
            }
        }
    }
    let result = json!({"cluster":client.profile.cluster,"endpoints":endpoints});
    if failed {
        Err(Failure::new(
            3,
            "unavailable",
            "one or more manager endpoints did not respond successfully",
        )
        .with_data(result))
    } else {
        Ok(result)
    }
}
fn metrics(client: &Client<'_>) -> Result<Value, Failure> {
    let mut endpoints = Vec::new();
    let mut failed = false;
    for endpoint in &client.profile.endpoints {
        let result = client.direct(
            endpoint,
            Message::Manager {
                cluster: client.profile.cluster.clone(),
                operation: inspection::METRICS,
                payload: Vec::new(),
            },
        );
        match result {
            Ok(Reply::Migration { status: 0, payload }) => {
                let metrics: inspection::Metrics = wire::decode(&payload)?;
                if metrics.api_version != 1 || metrics.cluster != client.profile.cluster {
                    return Err(Failure::new(
                        3,
                        "protocol",
                        "metrics cluster or API version mismatch",
                    ));
                }
                let mut observation = value(metrics)?;
                observation["endpoint"] = json!(endpoint);
                endpoints.push(observation);
            }
            reply => {
                failed = true;
                endpoints.push(json!({"endpoint":endpoint,"error":format!("{reply:?}")}));
            }
        }
    }
    let data = json!({"cluster":client.profile.cluster,"endpoints":endpoints});
    if failed {
        Err(Failure::new(3, "unavailable", "some manager metrics were unavailable").with_data(data))
    } else {
        Ok(data)
    }
}
fn shard_endpoint(
    client: &Client<'_>,
    shard: &registry::Shard,
) -> Result<(String, Value), Failure> {
    if let Some(group) = &shard.replicas {
        let (address, status) = sto_core::protocol::contracts::discover_leader(
            client.transport,
            shard.id,
            group,
            client.remaining()?,
        )
        .map_err(|error| Failure::new(6, "unhealthy", format!("shard {}: {error}", shard.id)))?;
        return Ok((address, value(status)?));
    }
    let address = &shard.endpoint;
    let reason = match client.direct(address, Message::ReplicaStatus) {
        Ok(Reply::ReplicaStatus(s))
            if s.owner == shard.id && s.group.is_none() && s.healthy && s.leader =>
        {
            return Ok((address.clone(), value(s)?));
        }
        Ok(reply) => format!("{reply:?}"),
        Err(error) => error.message,
    };
    Err(Failure::new(
        6,
        "unhealthy",
        format!(
            "shard {} has no healthy leader: {address}: {reason}",
            shard.id
        ),
    ))
}
fn data_endpoint(
    client: &Client<'_>,
    owner: u32,
    address: &Option<String>,
) -> Result<String, Failure> {
    if let Some(address) = address {
        profiles::endpoint(address)?;
        return Ok(address.clone());
    }
    let registry = client.registry()?;
    let shard = registry
        .shards
        .get(&owner)
        .ok_or_else(|| rejected("unknown shard"))?;
    Ok(shard_endpoint(client, shard)?.0)
}

fn health(client: &Client<'_>, shards: bool) -> Result<Value, Failure> {
    let mut data = status(client)?;
    let observations = data["endpoints"].as_array().expect("status array");
    if !observations.iter().any(|s| s["ready"] == true)
        || observations.iter().any(|s| s["healthy"] != true)
    {
        return Err(Failure::new(
            6,
            "unhealthy",
            "no authoritative manager or unhealthy manager replica",
        )
        .with_data(data));
    }
    if shards {
        let registry = client.registry()?;
        let mut reports = Vec::new();
        let mut failed = false;
        for shard in registry
            .shards
            .values()
            .filter(|s| registry::core::can_participate(s.phase))
        {
            match shard_endpoint(client, shard) {
                Ok((address, report)) => reports.push(
                    json!({"owner":shard.id,"endpoint":address,"status":report,"healthy":true}),
                ),
                Err(e) => {
                    failed = true;
                    reports.push(json!({"owner":shard.id,"healthy":false,"error":e.message}));
                }
            }
        }
        data["shards"] = json!(reports);
        if failed {
            return Err(Failure::new(
                6,
                "unhealthy",
                "one or more data shards have no healthy leader",
            )
            .with_data(data));
        }
    }
    Ok(data)
}
fn routes(client: &Client<'_>, table: Option<&str>, key: Option<&str>) -> Result<Value, Failure> {
    let manifest = client.manifest()?;
    let table_id = table
        .map(|name| {
            manifest
                .tables
                .iter()
                .find(|t| t.name == name || t.id.to_string() == name)
                .map(|t| t.id)
                .ok_or_else(|| rejected("unknown table"))
        })
        .transpose()?;
    let key = key.map(hex).transpose()?;
    let payload = client.call(control::SNAPSHOT, vec![], false)?;
    let snapshot = mako_sharding::routing_codec::decode(
        &payload,
        &(0..registry::core::ID_LIMIT).collect::<Vec<_>>(),
    )
    .map_err(control_error)?;
    let mut routes = Vec::new();
    for table in &snapshot.tables {
        if table_id.is_some_and(|id| id != table.table) {
            continue;
        }
        for (i, b) in table.boundaries.iter().enumerate() {
            let hi = table.boundaries.get(i + 1).map(|b| &b.start);
            if key
                .as_ref()
                .is_some_and(|k| k < &b.start || hi.is_some_and(|h| k >= h))
            {
                continue;
            }
            routes.push(json!({"table":table.table,"name":manifest.tables.iter().find(|t|t.id==table.table).map(|t|&t.name),"lo_hex":as_hex(&b.start),"hi_hex":hi.map(|h|as_hex(h)),"owner":b.grant.owner,"ownership_version":b.grant.ownership_version}));
        }
    }
    if key.is_some() && routes.is_empty() {
        return Err(rejected("table has no governed routing ranges"));
    }
    Ok(json!({"version":snapshot.version,"routes":routes}))
}
pub fn local(cli: &Cli, command: &Command) -> Option<Result<Value, Failure>> {
    match command {
        Command::Cluster(Cluster::Capabilities) => Some(Ok(
            json!({"version":env!("CARGO_PKG_VERSION"),"admin_schema_version":1,"features":["manager_status","manager_metrics","health","catalog","routing","shard_lifecycle","replica_membership","migration","durable_receipts","checkpoint","history","profiles","scripts","watch","completion"],"unsupported":["SQL","authentication/RBAC/TLS","online_server_config","portable_remote_backup_restore","forced_transaction_cancellation"],"row_api":"mako_client JSONL or mako-rocksdb Rust API","checkpoint":"local recovery compaction; not a portable backup"}),
        )),
        Command::Config(command) => Some(config(cli, command)),
        _ => None,
    }
}
fn config(cli: &Cli, command: &Config) -> Result<Value, Failure> {
    if let Config::Validate { file } = command {
        let config: manager::Config = profiles::read_json(file)?;
        config
            .validate()
            .map_err(|e| Failure::usage(e.to_string()))?;
        return Ok(
            json!({"valid":true,"cluster":config.cluster,"listen":config.listen,"scope":"syntax, catalog and bootstrap topology; no bind, storage open or quorum check"}),
        );
    }
    if matches!(command, Config::Show) {
        return value(profiles::resolve(cli)?);
    }
    let path = profiles::path(cli)?;
    let mut file = if matches!(command, Config::Set { .. }) && !path.exists() {
        profiles::Profiles::default()
    } else {
        profiles::load(cli)?
    };
    match command {
        Config::List => {
            return Ok(
                json!({"current":file.current,"contexts":file.contexts.iter().map(|(name,p)|json!({"name":name,"cluster":p.cluster,"endpoints":p.endpoints,"timeout_ms":p.timeout_ms,"format":p.format})).collect::<Vec<_>>()}),
            )
        }
        Config::Use { name } => {
            if !file.contexts.contains_key(name) {
                return Err(Failure::usage("unknown context"));
            }
            file.current = Some(name.clone());
        }
        Config::Set {
            name,
            cluster,
            endpoints,
            timeout_ms,
        } => {
            profiles::name_valid(name)?;
            let p = profiles::Profile {
                cluster: cluster.clone(),
                endpoints: endpoints.clone(),
                timeout_ms: *timeout_ms,
                format: cli.format.unwrap_or_default(),
            };
            p.validate()?;
            file.contexts.insert(name.clone(), p);
            if file.current.is_none() {
                file.current = Some(name.clone());
            }
        }
        Config::Remove { name } => {
            if file.contexts.remove(name).is_none() {
                return Err(Failure::usage("unknown context"));
            }
            if file.current.as_ref() == Some(name) {
                file.current = None;
            }
        }
        _ => unreachable!(),
    }
    profiles::save(&path, &file)?;
    Ok(json!({"path":path,"current":file.current,"saved":true}))
}
pub fn run(client: &Client<'_>, cli: &Cli, command: &Command) -> Result<Value, Failure> {
    match command {
        Command::Status => status(client),
        Command::Metrics => metrics(client),
        Command::Health { shards } => health(client, *shards),
        Command::Check => {
            let health = health(client, true)?;
            let manifest = client.manifest()?;
            let registry = client.registry()?;
            registry.validate(manifest.workers)?;
            let routes = routes(client, None, None)?;
            for route in routes["routes"].as_array().expect("routes") {
                let owner = route["owner"].as_u64().unwrap() as u32;
                if !registry::core::can_participate(registry.phase(owner)) {
                    return Err(Failure::new(
                        6,
                        "unhealthy",
                        "routing references an inactive shard",
                    )
                    .with_data(routes));
                }
            }
            Ok(
                json!({"healthy":true,"health":health,"routing":routes,"registry_version":registry.version,"scope":"authority, shard liveness, registry validity and routing ownership; not a row-level integrity scan"}),
            )
        }
        Command::Diagnostics => {
            let mut report = serde_json::Map::new();
            let mut failed = false;
            for (name, result) in [
                ("status", status(client)),
                ("metrics", metrics(client)),
                ("manifest", client.manifest().and_then(value)),
                ("registry", client.registry().map(registry_value)),
                ("routing", routes(client, None, None)),
                ("migrations", migration_page(client, 0, 100).and_then(value)),
            ] {
                match result {
                    Ok(v) => {
                        report.insert(name.into(), v);
                    }
                    Err(e) => {
                        failed = true;
                        report.insert(name.into(), json!({"error":e.message,"partial":e.data}));
                    }
                }
            }
            if failed {
                Err(
                    Failure::new(6, "partial", "diagnostic report is incomplete")
                        .with_data(Value::Object(report)),
                )
            } else {
                Ok(Value::Object(report))
            }
        }
        Command::Cluster(Cluster::Manifest) => value(client.manifest()?),
        Command::Table(command) => {
            let manifest = client.manifest()?;
            match command {
                Table::List => Ok(json!({"tables":manifest.tables})),
                Table::Show { name } => value(
                    manifest
                        .tables
                        .iter()
                        .find(|t| &t.name == name || t.id.to_string() == *name)
                        .ok_or_else(|| rejected("unknown table"))?,
                ),
            }
        }
        Command::Route(Route::List { table }) => routes(client, table.as_deref(), None),
        Command::Route(Route::Get { table, key_hex }) => routes(client, Some(table), Some(key_hex)),
        Command::Shard(command) => match command {
            Shard::List => Ok(registry_value(client.registry()?)),
            Shard::Show { id } => value(
                client
                    .registry()?
                    .shards
                    .get(id)
                    .ok_or_else(|| rejected("unknown shard"))?,
            ),
            Shard::Add {
                id,
                address,
                group,
                replicas,
                mutation,
            } => {
                crate::rpc::advertised(address).map_err(|e| Failure::usage(e.message))?;
                for endpoint in replicas {
                    crate::rpc::advertised(endpoint).map_err(|e| Failure::usage(e.message))?;
                }
                let group = match group {
                    None if !replicas.is_empty() => Some(assign_group(client, mutation)?),
                    group => *group,
                };
                let replicas = group.map(|group| wire::ReplicaSet {
                    group,
                    endpoints: if replicas.is_empty() {
                        vec![address.clone()]
                    } else {
                        replicas.clone()
                    },
                });
                change(
                    client,
                    cli,
                    mutation,
                    Action::Add {
                        id: *id,
                        endpoint: address.clone(),
                        replicas,
                    },
                )
            }
            Shard::Activate { id, mutation } => {
                change(client, cli, mutation, Action::Activate(*id))
            }
            Shard::Drain { id, mutation } => change(client, cli, mutation, Action::Drain(*id)),
            Shard::Remove { id, mutation } => change(client, cli, mutation, Action::Remove(*id)),
        },
        Command::Replica(command) => match command {
            Replica::List { owner } => value(client.replicas(*owner)?),
            Replica::AddLearner {
                owner,
                id,
                raft,
                address,
                expected_index,
                mutation,
            } => {
                replica_change(
                    client,
                    cli,
                    *owner,
                    *expected_index,
                    mutation,
                    ReplicaChange::AddLearner {
                        id: *id,
                        raft: raft.clone(),
                        endpoint: address.clone(),
                    },
                )
            }
            Replica::Promote {
                owner,
                id,
                expected_index,
                mutation,
            } => replica_change(
                client,
                cli,
                *owner,
                *expected_index,
                mutation,
                ReplicaChange::Promote(*id),
            ),
            Replica::Withdraw {
                owner,
                promotion,
                mutation,
            } => change(
                client,
                cli,
                mutation,
                Action::WithdrawPromotion {
                    id: *owner,
                    client: promotion.client,
                    sequence: promotion.sequence,
                },
            ),
            Replica::Remove {
                owner,
                id,
                expected_index,
                mutation,
            } => replica_change(
                client,
                cli,
                *owner,
                *expected_index,
                mutation,
                ReplicaChange::Remove(*id),
            ),
        },
        Command::Migration(command) => match command {
            Migration::List { after, limit } => value(migration_page(client, *after, *limit)?),
            Migration::Poll { id } => {
                let bytes = client.call(
                    control::ADMIN_POLL,
                    control::encode_nonce(id.nonce()).map_err(control_error)?,
                    true,
                )?;
                let (generation, outcome) =
                    control::decode_outcome(&bytes).map_err(control_error)?;
                let result = json!({"client":id.client,"sequence":id.sequence,"generation":generation,"outcome":match outcome {0=>"pending",1=>"committed",_=>"aborted"}});
                if outcome == 2 {
                    Err(rejected("migration aborted").with_data(result))
                } else {
                    Ok(result)
                }
            }
            Migration::Status { id } => {
                let result = migration_status(client, *id)?;
                if cli.wait {
                    wait_migration(client, *id, result)
                } else {
                    Ok(result)
                }
            }
            Migration::Begin {
                table,
                lo_hex,
                hi_hex,
                source,
                destination,
                id,
            } => submit(
                client,
                cli,
                Intent::MigrationBegin {
                    id: *id,
                    table: table.clone(),
                    lo_hex: lo_hex.clone(),
                    hi_hex: hi_hex.clone(),
                    source: *source,
                    destination: *destination,
                },
            ),
            Migration::Abort { id } => submit(client, cli, Intent::MigrationAbort { id: *id }),
        },
        Command::Request(command) => match command {
            Request::List { pending } => {
                let r = client.registry()?;
                Ok(
                    json!({"version":r.version,"receipts":r.receipts.values().filter(|r|!*pending || r.pending()).collect::<Vec<_>>()}),
                )
            }
            Request::Show { id } | Request::Wait { id } => {
                let r = client.registry()?;
                let receipt = r
                    .receipts
                    .get(&(id.client, id.sequence))
                    .cloned()
                    .ok_or_else(|| rejected("unknown registry request"))?;
                if matches!(command, Request::Wait { .. }) || cli.wait {
                    wait_receipt(client, *id, receipt)
                } else {
                    value(receipt)
                }
            }
            Request::Apply { file } => {
                let input: Value = profiles::read_json(file)?;
                let intent = if input.get("schema_version").is_some() {
                    let saved: Saved =
                        serde_json::from_value(input).map_err(|e| Failure::usage(e.to_string()))?;
                    if saved.schema_version != 1 || saved.cluster != client.profile.cluster {
                        return Err(Failure::usage(
                            "saved request version or cluster differs from connection",
                        ));
                    }
                    saved.request
                } else {
                    Intent::Registry(
                        serde_json::from_value(input).map_err(|e| Failure::usage(e.to_string()))?,
                    )
                };
                submit(client, cli, intent)
            }
        },
        Command::Checkpoint(Checkpoint::Manager) => {
            client.call(manager::CHECKPOINT, vec![], true)?;
            Ok(json!({"kind":"manager","completed":true,"portable_backup":false}))
        }
        Command::History(history) => {
            let (owner, address, change) = match history {
                History::Status { owner, address } => (*owner, address, None),
                History::Set {
                    owner,
                    address,
                    window,
                    max_snapshot_age_seconds,
                } => {
                    let options = wire::HistoryOptions {
                        window: *window,
                        max_snapshot_age_seconds: *max_snapshot_age_seconds,
                    };
                    if options == Default::default() {
                        return Err(Failure::usage(
                            "specify --window or --max-snapshot-age-seconds",
                        ));
                    }
                    options.validate(false).map_err(Failure::usage)?;
                    (*owner, address, Some(options))
                }
            };
            let address = data_endpoint(client, owner, address)?;
            let reply = client
                .direct(&address, Message::History { owner, change })
                .map_err(|e| {
                    if change.is_some() {
                        Failure::unknown(e.message)
                    } else {
                        e
                    }
                })?;
            match reply {
                Reply::History {
                    owner: actual,
                    status,
                } if actual == owner => {
                    let status = status?;
                    let mut data = value(status)?;
                    data["cutoff"] = json!(as_hex(&status.cutoff.to_be_bytes()));
                    data["oldest_snapshot"] =
                        json!(status.oldest_snapshot.map(|t| as_hex(&t.to_be_bytes())));
                    data["oldest_unfinished"] =
                        json!(status.oldest_unfinished.map(|t| as_hex(&t.to_be_bytes())));
                    data["owner"] = json!(owner);
                    data["endpoint"] = json!(address);
                    Ok(data)
                }
                Reply::Error(e) => Err(e.into()),
                _ => Err(Failure::unknown("unexpected history reply")),
            }
        }
        Command::Checkpoint(Checkpoint::Shard { owner, address }) => {
            let address = data_endpoint(client, *owner, address)?;
            match client
                .direct(&address, Message::Checkpoint { owner: *owner })
                .map_err(|e| Failure::unknown(e.message))?
            {
                Reply::Checkpoint {
                    owner: actual,
                    position,
                } if actual == *owner => {
                    let (index, term) = position?;
                    Ok(
                        json!({"kind":"shard","owner":owner,"endpoint":address,"index":index,"term":term,"portable_backup":false}),
                    )
                }
                Reply::Error(e) => Err(e.into()),
                _ => Err(Failure::unknown("unexpected checkpoint reply")),
            }
        }
        _ => Err(Failure::usage("command must be handled locally")),
    }
}
