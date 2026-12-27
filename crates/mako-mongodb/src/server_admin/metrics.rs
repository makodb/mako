//! Per-listener counters. The hot path uses the already decoded command,
//! existing reply and actual wire sizes. No client values are retained.
mod collection;
mod planner;
use super::*;
use crate::wire::FrameSize;
pub(crate) use collection::WriteTimer;
use mako_mongodb_compression::Algorithm;
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Clients {
    pub current: usize,
    pub active: usize,
    pub exhaust_hello: i64,
    pub exhaust_legacy: i64,
    pub awaiting_topology: i64,
    pub readers: usize,
    pub writers: usize,
    pub pending: usize,
}

pub(crate) struct Metrics {
    pub(super) started: Instant,
    pub(super) limit: usize,
    connections: AtomicU64,
    rejected: AtomicU64,
    data: Mutex<Data>,
    usage: Mutex<BTreeMap<String, Usage>>,
}

#[derive(Default, Clone)]
pub(super) struct Data {
    incoming: Bytes,
    outgoing: Bytes,
    requests: i64,
    // insert, query, update, delete, getmore, command
    operations: [i64; 6],
    relaxed: [i64; 5],
    // deleted, inserted, returned, updated
    documents: [i64; 4],
    commands: BTreeMap<&'static str, CommandCounts>,
    planner: planner::Trials,
    read_locks: i64,
    write_locks: i64,
    waits: i64,
    wait_time: i64,
    latencies: [Latency; 4],
    working: [Latency; 4],
}

#[derive(Default, Clone)]
struct CommandCounts {
    total: i64,
    failed: i64,
}

#[derive(Default, Clone)]
struct Bytes {
    logical: i64,
    physical: i64,
    // Uncompressed and compressed payloads, indexed by compressor ID - 1.
    compressed: [[i64; 2]; 3],
}

impl Bytes {
    fn record(&mut self, size: FrameSize, algorithm: Option<Algorithm>) {
        self.logical += size.logical as i64;
        self.physical += size.physical as i64;
        if let Some(algorithm) = algorithm {
            let entry = &mut self.compressed[algorithm as usize - 1];
            entry[0] += size.logical.saturating_sub(16) as i64;
            entry[1] += size.physical.saturating_sub(25) as i64;
        }
    }
}

#[derive(Default, Clone)]
struct Latency {
    time: i64,
    count: i64,
    buckets: [i64; 32],
}
impl Latency {
    fn record(&mut self, micros: i64) {
        self.record_batch(micros, 1);
    }

    // A command clock can cover several statements or statistics
    // requests. Preserve the full elapsed time in at most two bins.
    fn record_batch(&mut self, micros: i64, n: i64) {
        if n <= 0 {
            return;
        }
        self.time = self.time.saturating_add(micros);
        self.count = self.count.saturating_add(n);
        let each = micros / n;
        let extra = micros % n;
        for (time, count) in [(each, n - extra), (each.saturating_add(1), extra)] {
            let bin = time.max(1).ilog2().min(31) as usize;
            self.buckets[bin] = self.buckets[bin].saturating_add(count);
        }
    }
    fn document(&self, histogram: bool) -> Document {
        let mut result = Document::new();
        if histogram {
            let bins: Vec<_> = self
                .buckets
                .iter()
                .enumerate()
                .filter(|(_, n)| **n > 0)
                .map(|(i, n)| doc! {"micros":1_i64<<i,"count":*n})
                .collect();
            result.insert("histogram", bins);
        }
        result.insert("latency", self.time);
        result.insert("ops", self.count);
        result.insert("queryableEncryptionLatencyMicros", 0_i64);
        result
    }
}

pub(crate) fn reads(name: &str) -> bool {
    matches!(
        name,
        "find"
            | "aggregate"
            | "count"
            | "distinct"
            | "getMore"
            | "listIndexes"
            | "collStats"
            | "validate"
            | "dataSize"
            | "dbStats"
            | "listCollections"
    )
}

pub(crate) fn writes(name: &str) -> bool {
    matches!(
        name,
        "insert"
            | "update"
            | "delete"
            | "bulkWrite"
            | "findAndModify"
            | "findandmodify"
            | "createIndexes"
            | "dropIndexes"
            | "collMod"
            | "compact"
            | "reIndex"
    )
}

fn number(doc: &Document, key: &str) -> i64 {
    match doc.get(key) {
        Some(Bson::Int32(v)) => i64::from(*v),
        Some(Bson::Int64(v)) => *v,
        Some(Bson::Double(v)) => *v as i64,
        _ => 0,
    }
}

fn attempted(command: &Document, reply: &Document, field: &str) -> i64 {
    let count = command
        .get_array(field)
        .map_or(0, |array| array.len() as i64);
    if command.get_bool("ordered") != Ok(false) {
        if let Some(error) = reply
            .get_array("writeErrors")
            .ok()
            .and_then(|a| a.first())
            .and_then(Bson::as_document)
        {
            return count.min(number(error, "index") + 1);
        }
    }
    count
}

impl Data {
    fn record(
        &mut self,
        name: &str,
        cmd: &Document,
        reply: &Document,
        elapsed: i64,
        waited: i64,
    ) -> i64 {
        // View count and distinct commands return an integral ok value.
        let failed = number(reply, "ok") != 1;
        let key = crate::command_catalog::canonical(name.as_bytes()).unwrap_or("unknown");
        let command = self.commands.entry(key).or_default();
        command.total += 1;
        command.failed += i64::from(failed);
        let mut statements = 1;
        let n = number(reply, "n");
        match name {
            "insert" => {
                self.operations[0] += attempted(cmd, reply, "documents");
                self.documents[1] += n;
            }
            "find" | "aggregate" => self.operations[1] += 1,
            "update" => {
                statements = attempted(cmd, reply, "updates");
                self.operations[2] += statements;
                let upserted = reply.get_array("upserted").map_or(0, |v| v.len() as i64);
                self.documents[1] += upserted;
                self.documents[3] += n.saturating_sub(upserted).max(0);
            }
            "delete" => {
                statements = attempted(cmd, reply, "deletes");
                self.operations[3] += statements;
                self.documents[0] += n;
            }
            "getMore" => self.operations[4] += 1,
            "findAndModify" | "findandmodify" => {
                self.operations[5] += 1;
                if let Ok(last) = reply.get_document("lastErrorObject") {
                    let index = if cmd.get_bool("remove") == Ok(true) {
                        0
                    } else if last.contains_key("upserted") {
                        1
                    } else {
                        3
                    };
                    self.documents[index] += number(last, "n");
                }
            }
            "bulkWrite" => {
                self.operations[5] += 1;
                self.documents[0] += number(reply, "nDeleted");
                self.documents[1] += number(reply, "nInserted") + number(reply, "nUpserted");
                self.documents[3] += number(reply, "nMatched");
            }
            _ => self.operations[5] += 1,
        }
        if let Ok(cursor) = reply.get_document("cursor") {
            let first = cursor.get_array("firstBatch").ok();
            if let Some(batch) = first.or_else(|| cursor.get_array("nextBatch").ok()) {
                self.documents[2] += batch.len() as i64;
            }
        }
        let class = if writes(name) {
            2
        } else if reads(name) {
            1
        } else {
            0
        };
        if class == 1 {
            self.read_locks += statements;
        }
        if class == 2 {
            self.write_locks += statements;
        }
        if waited != 0 {
            self.waits += 1;
            self.wait_time = self.wait_time.saturating_add(waited);
        }
        self.latencies[class].record(elapsed);
        self.working[class].record(elapsed.saturating_sub(waited).max(0));
        statements
    }

    pub(super) fn operations(&self, replica: bool) -> Document {
        let [insert, query, update, delete, more, command] =
            if replica { [0_i64; 6] } else { self.operations };
        let mut counters = doc! {"insert":insert,"query":query,"update":update,"delete":delete,"getmore":more,"command":command};
        if !replica && self.relaxed != [0; 5] {
            let [insert, update, empty, absent, accepted] = self.relaxed;
            counters.insert(
                "constraintsRelaxed",
                doc! {
                    "insertOnExistingDoc":insert,"updateOnMissingDoc":update,"deleteWasEmpty":empty,
                    "deleteFromMissingNamespace":absent,"acceptableErrorInCommand":accepted
                },
            );
        }
        counters
    }

    pub(super) fn network(&self) -> Document {
        let mut compression = Document::new();
        for algorithm in [Algorithm::Snappy, Algorithm::Zstd, Algorithm::Zlib] {
            let i = algorithm as usize - 1;
            let [out, physical_out] = self.outgoing.compressed[i];
            let [input, physical_in] = self.incoming.compressed[i];
            compression.insert(
                algorithm.name(),
                doc! {
                    "compressor":{"bytesIn":out,"bytesOut":physical_out},
                    "decompressor":{"bytesIn":physical_in,"bytesOut":input}
                },
            );
        }
        doc! {"bytesIn":self.incoming.logical,"bytesOut":self.outgoing.logical,
        "physicalBytesIn":self.incoming.physical,"physicalBytesOut":self.outgoing.physical,
        "numSlowDNSOperations":0_i64,"numSlowSSLOperations":0_i64,"numRequests":self.requests,"compression":compression}
    }

    pub(super) fn latency(&self, working: bool, histogram: bool) -> Document {
        let values = if working {
            &self.working
        } else {
            &self.latencies
        };
        let mut result = Document::new();
        for (name, value) in ["commands", "reads", "writes", "transactions"]
            .iter()
            .zip(values)
        {
            result.insert(*name, value.document(histogram));
        }
        result
    }

    pub(super) fn locks(&self) -> Document {
        let mut global = doc! {"acquireCount":{"r":self.read_locks,"w":self.write_locks}};
        if self.waits > 0 {
            global.insert("acquireWaitCount", doc! {"w":self.waits});
            global.insert("timeAcquiringMicros", doc! {"w":self.wait_time});
        }
        doc! {"Global":global}
    }

    pub(super) fn metrics(&self, cursor: Document) -> Document {
        let mut commands = Document::new();
        for name in crate::command_listing::names() {
            let entry = self.commands.get(name.as_str());
            commands.insert(name.as_str(),doc!{"failed":entry.map_or(0,|v|v.failed),"rejected":0_i64,"total":entry.map_or(0,|v|v.total)});
        }
        let [deleted, inserted, returned, updated] = self.documents;
        doc! {"commands":commands,
        "query":{"multiPlanner":self.planner.document()},
        "cursor":cursor,
        "document":{"deleted":deleted,"inserted":inserted,"returned":returned,"updated":updated}}
    }
}

const SECTIONS: [&str; 9] = [
    "total",
    "readLock",
    "writeLock",
    "queries",
    "getmore",
    "insert",
    "update",
    "remove",
    "commands",
];

const MAX_NAMESPACES: usize = 8192;

#[derive(Default)]
struct Usage {
    entries: [(i64, i64); 9],
    latencies: Box<[Latency; 3]>,
}

fn compact(n: i64) -> Bson {
    i32::try_from(n).map(Bson::Int32).unwrap_or(Bson::Int64(n))
}

impl Usage {
    fn add(&mut self, section: usize, elapsed: i64, count: i64) {
        let entry = &mut self.entries[section];
        entry.0 = entry.0.saturating_add(elapsed);
        entry.1 = entry.1.saturating_add(count);
    }
    fn document(entries: [(i64, i64); 9]) -> Document {
        let mut doc = Document::new();
        for (name, (time, count)) in SECTIONS.iter().zip(entries) {
            doc.insert(*name, doc! {"time":compact(time),"count":compact(count)});
        }
        doc
    }
}

pub(crate) enum OplogEvent {
    Insert,
    Update,
    Delete,
    InsertOnExisting,
    UpdateOnMissing,
    EmptyDelete,
    AcceptedCommand,
}

impl OplogEvent {
    /// The command reply has no per-entry kind or pre-image information.
    /// Account for each attempted write at the point its namespace resolves.
    pub(crate) fn record(self) {
        let Ok(registry) = operation::registry() else {
            return;
        };
        let mut data = registry
            .metrics
            .data
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let counter = match self {
            Self::Insert => &mut data.operations[0],
            Self::Update => &mut data.operations[2],
            Self::Delete => &mut data.operations[3],
            Self::InsertOnExisting => &mut data.relaxed[0],
            Self::UpdateOnMissing => &mut data.relaxed[1],
            Self::EmptyDelete => &mut data.relaxed[2],
            Self::AcceptedCommand => &mut data.relaxed[4],
        };
        *counter += 1;
    }
}

impl Metrics {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            started: Instant::now(),
            limit,
            connections: AtomicU64::new(0),
            rejected: AtomicU64::new(0),
            data: Mutex::default(),
            usage: Mutex::default(),
        }
    }
    pub(crate) fn connected(&self) {
        self.connections.fetch_add(1, Ordering::Relaxed);
    }
    pub(crate) fn rejected(&self) {
        self.rejected.fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn connection_info(&self, clients: &Clients) -> Document {
        let bounded = |n: u64| n.min(i32::MAX as u64) as i32;
        doc! {"current":bounded(clients.current as u64),
        "available":bounded(self.limit.saturating_sub(clients.current) as u64),
        "totalCreated":bounded(self.connections.load(Ordering::Relaxed)),
        "rejected":bounded(self.rejected.load(Ordering::Relaxed)),
        "active":bounded(clients.active as u64),"queuedForEstablishment":0_i64,
        "establishmentRateLimit":{"rejected":0_i64,"exempted":0_i64,"interruptedDueToClientDisconnect":0_i64},
        "threaded":bounded(clients.current as u64),"exhaustIsMaster":clients.exhaust_legacy,"exhaustHello":clients.exhaust_hello,
        "awaitingTopologyChanges":clients.awaiting_topology,"loadBalanced":0_i64}
    }
    pub(crate) fn incoming(&self, bytes: FrameSize, algorithm: Option<Algorithm>) {
        let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
        data.incoming.record(bytes, algorithm);
        data.requests += 1;
    }
    pub(crate) fn outgoing(&self, bytes: FrameSize, algorithm: Option<Algorithm>) {
        self.data
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .outgoing
            .record(bytes, algorithm);
    }

    pub(super) fn snapshot(&self) -> Data {
        self.data.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(crate) fn completed(
        &self,
        cmd: &Document,
        reply: &Document,
        duration: Duration,
        waited: u64,
        source: Option<&str>,
    ) {
        let Some(name) = cmd.keys().next().and_then(bson::FieldName::as_str) else {
            return;
        };
        let elapsed = duration.as_micros().min(i64::MAX as u128) as i64;
        let statements = self.data.lock().unwrap_or_else(|e| e.into_inner()).record(
            name,
            cmd,
            reply,
            elapsed,
            waited.min(i64::MAX as u64) as i64,
        );
        let Ok(database) = cmd.get_str("$db") else {
            return;
        };
        let success = number(reply, "ok") == 1;
        if database.len() > 64 || reply.contains_key("help") {
            return;
        }
        if !success && matches!(name, "renameCollection" | "dropDatabase" | "drop") {
            return;
        }
        if name == "dropDatabase" {
            let prefix = format!("{database}.");
            self.usage
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|ns, _| !ns.starts_with(&prefix));
            return;
        }
        if name == "renameCollection" {
            if let (Ok(from), Ok(to)) = (cmd.get_str(name), cmd.get_str("to")) {
                let mut usage = self.usage.lock().unwrap_or_else(|e| e.into_inner());
                usage.remove(from);
                usage.remove(to);
            }
            return;
        }
        if !reads(name)
            && !writes(name)
            && !matches!(name, "drop" | "create" | "collstats" | "explain")
        {
            return;
        }
        let event = collection::Event {
            database,
            name,
            command: cmd,
            reply,
            source,
            elapsed,
        };
        let Some(namespace) = event.namespace() else {
            return;
        };
        let mut usage = self.usage.lock().unwrap_or_else(|e| e.into_inner());
        if name == "drop" {
            usage.remove(&namespace);
            if let Some(source) = source {
                usage.remove(source);
            }
            return;
        }
        event.record(&mut usage, &namespace);
        if !success || name == "explain" {
            return;
        }
        let Some(row) = collection::entry(&mut usage, &namespace) else {
            return;
        };
        row.add(0, elapsed, statements);
        if reads(name) {
            row.add(1, elapsed, statements);
        }
        if writes(name) {
            row.add(2, elapsed, statements);
        }
        let section = match name {
            "find" => 3,
            "getMore" => 4,
            "insert" => 5,
            "update" => 6,
            "delete" => 7,
            _ => 8,
        };
        row.add(section, elapsed, statements);
    }

    pub(crate) fn stats_reads(&self, namespace: &str, elapsed: Duration, count: i64) {
        if count == 0 {
            return;
        }
        let mut usage = self.usage.lock().unwrap_or_else(|e| e.into_inner());
        let Some(row) = collection::entry(&mut usage, namespace) else {
            return;
        };
        row.latencies[1].record_batch(elapsed.as_micros().min(i64::MAX as u128) as i64, count);
    }

    pub(crate) fn collection_latency(&self, namespace: &str, histograms: bool) -> Document {
        let mut values = self
            .usage
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(namespace)
            .map(|row| (*row.latencies).clone())
            .unwrap_or_default();
        if let Some(elapsed) = operation::running_aggregate_micros() {
            values[1].record(elapsed);
        }
        doc! {"commands":values[0].document(histograms),"reads":values[1].document(histograms),
        "writes":values[2].document(histograms),"transactions":Latency::default().document(histograms)}
    }

    pub(super) fn top(&self) -> Document {
        let rows = self
            .usage
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(key, row)| (key.clone(), row.entries))
            .collect::<Vec<_>>();
        let mut totals = doc! {"note":"all times in microseconds"};
        for (namespace, usage) in rows {
            totals.insert(namespace, Usage::document(usage));
        }
        doc! {"totals":totals,"ok":1.0}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        document::{Context, Engine},
        storage::Store,
    };

    #[test]
    fn embedded_metrics_follow_the_attached_engine_and_live_cursor() {
        let directory = tempfile::tempdir().unwrap();
        for (persistent, store) in [
            (false, Store::in_memory().unwrap()),
            (true, Store::open(directory.path()).unwrap()),
        ] {
            let mut c = Context::new(Engine::new(store)).unwrap();
            let insert =
                doc! {"insert":"rows","documents":[{"_id":1},{"_id":2},{"_id":3}],"$db":"db"};
            assert_eq!(c.execute(&insert, 11).get_i32("n"), Ok(3));
            let query = c.execute(&doc! {"find":"rows","batchSize":1,"$db":"db"}, 11);
            let id = query.get_document("cursor").unwrap().get_i64("id").unwrap();
            let status = doc! {"serverStatus":1,"$db":"admin"};
            let report = c.execute(&status, 11);
            assert_eq!(report.get_f64("ok"), Ok(1.0), "{report:?}");
            assert_eq!(
                report
                    .get_document("storageEngine")
                    .unwrap()
                    .get_bool("persistent"),
                Ok(persistent)
            );
            assert_eq!(
                report
                    .get_document("catalogStats")
                    .unwrap()
                    .get_i32("collections"),
                Ok(1)
            );
            assert_eq!(
                report.get_document("opcounters").unwrap().get_i64("insert"),
                Ok(3)
            );
            let cursor = |report: &Document| {
                report
                    .get_document("metrics")
                    .unwrap()
                    .get_document("cursor")
                    .unwrap()
                    .clone()
            };
            let opened = cursor(&report);
            assert_eq!(opened.get_i64("totalOpened"), Ok(1));
            assert_eq!(opened.get_document("open").unwrap().get_i64("total"), Ok(1));
            let more = doc! {"getMore":id,"collection":"rows","$db":"db"};
            assert_eq!(c.execute(&more, 11).get_f64("ok"), Ok(1.0));
            let final_state = cursor(&c.execute(&status, 11));
            assert_eq!(final_state.get_i64("moreThanOneBatch"), Ok(1));
            assert_eq!(
                final_state.get_document("open").unwrap().get_i64("total"),
                Ok(0)
            );
            assert_eq!(
                c.execute(&doc! {"dropDatabase":1,"$db":"db"}, 11)
                    .get_f64("ok"),
                Ok(1.0)
            );
            let top = c.execute(&doc! {"top":1,"$db":"admin"}, 11);
            assert!(!top.get_document("totals").unwrap().contains_key("db.rows"));
            let after = c.execute(&status, 11);
            assert_eq!(
                after
                    .get_document("catalogStats")
                    .unwrap()
                    .get_i32("collections"),
                Ok(0)
            );
            assert_eq!(
                c.execute(&doc! {"shutdown":1,"$db":"admin"}, 11)
                    .get_i32("code"),
                Ok(13)
            );
        }
    }

    #[test]
    fn compression_totals_separate_payloads_from_protocol_headers() {
        let metrics = Metrics::new(3);
        let small = FrameSize {
            logical: 120,
            physical: 67,
        };
        let large = FrameSize {
            logical: 946,
            physical: 192,
        };
        metrics.incoming(small, Some(Algorithm::Snappy));
        metrics.outgoing(large, Some(Algorithm::Snappy));
        metrics.outgoing(FrameSize::default(), Some(Algorithm::Snappy));
        let network = metrics.snapshot().network();
        assert_eq!(network.get_i64("bytesIn"), Ok(120));
        assert_eq!(network.get_i64("physicalBytesOut"), Ok(192));
        assert_eq!(
            network
                .get_document("compression")
                .unwrap()
                .get_document("snappy")
                .unwrap(),
            &doc! {
                "compressor":{"bytesIn":930_i64,"bytesOut":167_i64},"decompressor":{"bytesIn":42_i64,"bytesOut":104_i64}
            }
        );
    }
}
