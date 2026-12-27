//! Build only selected serverStatus sections. Take short snapshots of each
//! registry before rendering BSON or reading process and catalog information.
use super::*;
use crate::operation_command::truthy;

fn flag(command: &Document, field: &str, default: bool) -> Result<bool> {
    command
        .get(field)
        .map(truthy)
        .transpose()
        .map(|v| v.unwrap_or(default))
}

fn filter_metrics(data: &mut Document, options: &Document) -> Result<()> {
    for (key, value) in options {
        let Some(metric) = data.get_mut(key) else {
            continue;
        };
        match value {
            Bson::Boolean(true)=>(),
            Bson::Boolean(false)=>{data.remove(key);}
            Bson::Document(sub) if metric.as_document().is_some()=>{
                filter_metrics(metric.as_document_mut().unwrap(),sub)?;
            }
            _=>return Err(Error::new(357,"InvalidBSONType","Exclusion value must be a boolean for leaf nodes. Nonleaf nodes may also accept a nested object.")),
        }
    }
    Ok(())
}

pub(super) fn describe(
    registry: &operation::Registry,
    request: &Request<'_>,
    backend: Option<(&crate::document::Engine, &mut crate::storage::Worker)>,
) -> Result<Document> {
    let cmd = &request.metadata.command;
    let all = flag(cmd, "all", false)?;
    let none = flag(cmd, "none", false)?;
    if all && none {
        return Err(Error::new(
            72,
            "InvalidOptions",
            "Cannot provide both 'all' and 'none' options",
        ));
    }
    let enabled = |key: &str| -> Result<bool> { Ok(all || flag(cmd, key, !none)?) };
    let runtime = &registry.metrics;
    let uptime = runtime.started.elapsed();
    let micros = uptime.as_micros().min(i64::MAX as u128) as i64;
    let mut result = doc! {"host":registry.host(),"version":crate::connection_diagnostic::VERSION,
    "process":"mako-mongodb","service":["shard"],"pid":i64::from(std::process::id()),
    "uptime":uptime.as_secs_f64(),"uptimeMillis":micros/1000,"uptimeEstimate":micros/1_000_000,
    "localTime":bson::DateTime::now()};
    let engine = if let Some((engine, worker)) = backend {
        if enabled("repl")? {
            if let Some(member) = engine.replica_status()? {
                result.insert("repl", member);
            }
        }
        if enabled("catalogStats")? {
            result.insert("catalogStats", engine.catalog_counts(worker)?);
        }
        if enabled("changeStreamPreImages")? {
            if let Some(images) = engine.image_stats(worker)? {
                result.insert("changeStreamPreImages", images);
            }
        }
        engine.oplog_stats(
            worker,
            &mut result,
            all || flag(cmd, "oplog", false)?,
            enabled("oplogTruncation")?,
        )?;
        Some(engine)
    } else {
        None
    };
    let clients = registry.client_counts()?;
    if enabled("connections")? {
        result.insert("connections", runtime.connection_info(&clients));
    }
    if enabled("extra_info")? {
        result.insert("extra_info", host::extra());
    }
    if enabled("featureCompatibilityVersion")? {
        result.insert(
            "featureCompatibilityVersion",
            doc! {"major":8,"minor":0,"transitioning":0},
        );
    }
    if enabled("globalLock")? {
        let pending = clients.pending as i32;
        let (r, w) = (clients.readers as i32, clients.writers as i32);
        result.insert(
            "globalLock",
            doc! {"totalTime":micros,"currentQueue":{"total":pending,"readers":0,"writers":pending},
            "activeClients":{"total":r+w,"readers":r,"writers":w}},
        );
    }
    let data = runtime.snapshot();
    if enabled("locks")? {
        result.insert("locks", data.locks());
    }
    if enabled("logicalSessionRecordCache")? {
        if let Some(engine) = &engine {
            let active = engine.session_count()?.min(i64::from(i32::MAX)) as i32;
            result.insert(
                "logicalSessionRecordCache",
                doc! {"activeSessionsCount":active},
            );
        }
    }
    if enabled("network")? {
        result.insert("network", data.network());
    }
    for (section, working) in [("opLatencies", false), ("opWorkingTime", true)] {
        if enabled(section)? {
            let histogram = if let Ok(opts) = cmd.get_document(section) {
                flag(opts, "histograms", false)?
            } else {
                false
            };
            result.insert(section, data.latency(working, histogram));
        }
    }
    if enabled("opcounters")? {
        result.insert("opcounters", data.operations(false));
    }
    if enabled("opcountersRepl")? {
        result.insert("opcountersRepl", data.operations(true));
    }
    if enabled("querySettings")? {
        result.insert("querySettings", doc! {"count":0,"size":0,"rejectCount":0});
    }
    if enabled("security")? {
        if let Some(engine) = engine {
            let mut security = doc! {"authentication":engine.authentication().status()};
            if let Some(tls) = engine.tls().status()? {
                security.extend(tls);
            }
            result.insert("security", security);
        }
    }
    if enabled("transactions")? {
        if let Some(stats) = engine.and_then(|engine| engine.transaction_stats()) {
            result.insert("transactions", stats);
        }
    }
    if enabled("storageEngine")? {
        if let Some(engine) = &engine {
            let persistent = engine.persistent();
            let name = if persistent { "sto-rocksdb" } else { "memory" };
            result.insert(
                "storageEngine",
                doc! {"name":name,"supportsCommittedReads":false,
                "supportsPendingDrops":true,"supportsSnapshotReadConcern":false,"readOnly":false,
                "persistent":persistent,"backupCursorOpen":false},
            );
        }
    }
    // mem belongs to the metrics tree and follows its switch, independently
    // of the all override used for individual serverStatus sections.
    if flag(cmd, "metrics", !none)? {
        let cursor = if let Some(engine) = &engine {
            engine.cursor_metrics()?
        } else {
            Document::new()
        };
        let mut metrics = data.metrics(cursor);
        if let Some(engine) = engine {
            metrics.insert("ttl", engine.ttl_metrics());
        }
        if let Ok(options) = cmd.get_document("metrics") {
            filter_metrics(&mut metrics, options)?;
        }
        result.insert("mem", host::memory());
        result.insert("metrics", metrics);
    }
    crate::session_cache::check_interrupt()?;
    result.insert("ok", 1.0);
    Ok(result)
}
