//! Node-local foreground and background compaction. The legacy foreground
//! command validates its options after admission. The typed autoCompact
//! command validates the same options before help and database checks.
use super::*;
use crate::{
    administrative::Request,
    ddl_request::{missing, unknown, wrong_type, wrong_types},
    request_metadata,
};
use std::{
    collections::HashSet,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub(crate) const COMPACT_HELP: &str = "compact collection\nwarning: this operation has blocking behaviour and is slow. You can cancel with killOp()\n{ compact : <collection_name>, [dryRun:<bool>], [force:<bool>], [freeSpaceTargetMB:<int64_t>] }\n  dryRun - runs only the estimation phase of the compact operation\n  force - allows to run on a replica set primary\n  freeSpaceTargetMB - minimum amount of space recoverable for compaction to proceed\n";
pub(crate) const AUTO_HELP: &str = "enable auto compaction for a database\nwarning: compact operation has blocking behaviour and is slow, enabling auto compact will allow compact to run on any collection at any time. You can cancel by disabling auto compact.\n{ autoCompact : <bool>, [freeSpaceTargetMB:<int64_t>], [runOnce:<bool>] }\n  freeSpaceTargetMB - minimum amount of space recoverable for compaction to proceed\n  runOnce - executes compaction on the database only once\n";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Settings {
    target_mb: i64,
    once: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            target_mb: 20,
            once: false,
        }
    }
}

#[derive(Default)]
struct Options {
    settings: Settings,
    enabled: Option<bool>,
    dry_run: bool,
}

fn options(request: &Request<'_>, name: &str) -> Result<Options> {
    let auto = name == "autoCompact";
    let mut result = Options::default();
    let mut seen = HashSet::new();
    for field in &request.fields.0[1..] {
        match field.name.as_str() {
            Some(key @ ("runOnce" | "force" | "dryRun")) if auto == matches!(key, "runOnce") => {
                if field.is_null() {
                    continue;
                }
                let flag = field
                    .value
                    .as_bool()
                    .ok_or_else(|| wrong_type(&format!("{name}.{key}"), &field.value, "bool"))?;
                field.check_duplicate(&mut seen, name)?;
                match key {
                    "runOnce" => result.settings.once = flag,
                    "dryRun" => result.dry_run = flag,
                    "force" => (), // Replica admission has already checked the primary.
                    _ => unreachable!(),
                }
            }
            Some("freeSpaceTargetMB") => {
                if field.is_null() {
                    continue;
                }
                let size = crate::key::numeric_i64(&field.value)?.ok_or_else(|| {
                    wrong_types(
                        &format!("{name}.freeSpaceTargetMB"),
                        &field.value,
                        "long, decimal, double, int",
                    )
                })?;
                field.check_duplicate(&mut seen, name)?;
                if size < 1 {
                    return Err(Error::bad_value(format!(
                        "BSON field 'freeSpaceTargetMB' value must be >= 1, actual value '{size}'"
                    )));
                }
                result.settings.target_mb = size;
            }
            Some(key) if request_metadata::FIELDS.contains(&key) => continue,
            _ => return Err(unknown(name, &field.name)),
        }
    }
    if auto {
        let field = &request.fields.0[0];
        if field.is_null() {
            return Err(missing("autoCompact.autoCompact"));
        }
        result.enabled = Some(
            field
                .value
                .as_bool()
                .ok_or_else(|| wrong_type("autoCompact.autoCompact", &field.value, "bool"))?,
        );
    }
    Ok(result)
}

impl Store {
    pub(crate) fn compact(
        &self,
        worker: &mut Worker,
        command: &Document,
        raw: Option<&[u8]>,
        sequences: bool,
    ) -> Result<Document> {
        let req = Request::legacy(command, raw, "compact", sequences)?;
        let command = &req.metadata.command;
        let help = req.help_requested()?;
        crate::plan_cache_clear::validate_namespace_prefix(command)?;
        if help {
            return Ok(doc! {"help":format!("help for: compact {COMPACT_HELP}"),"ok":1.0});
        }
        let target = crate::plan_cache_clear::Request::parse(command, raw)?;
        crate::operation::set_deadline(target.deadline);
        let opts = options(&req, "compact")?;
        self.await_write_access()?;
        let collection = self.read_transaction(worker, |tx| {
            if let Some(bucket) = tx.logical_bucket(target.database, target.collection)? {
                return Ok(bucket.metadata);
            }
            tx.lookup_collection(target.database, target.collection)
                .map_err(|error| {
                    if error.code == 166 {
                        Error::new(166, "CommandNotSupportedOnView", "can't compact a view")
                    } else {
                        error
                    }
                })?
                .ok_or_else(|| Error::new(26, "NamespaceNotFound", "collection does not exist"))
        })?;
        let bytes = self.compact_collection(&collection, opts.settings, opts.dry_run, || false)?;
        let number = i32::try_from(bytes)
            .map(Bson::Int32)
            .unwrap_or_else(|_| Bson::Int64(i64::try_from(bytes).unwrap_or(i64::MAX)));
        let key = if opts.dry_run {
            "estimatedBytesFreed"
        } else {
            "bytesFreed"
        };
        Ok(doc! {key:number,"ok":1.0})
    }

    pub(crate) fn auto_compact(&self, command: &Document, raw: Option<&[u8]>) -> Result<Document> {
        let req = Request::parse(command, raw, "autoCompact", false)?;
        let options = options(&req, "autoCompact")?;
        if req.help_requested()? {
            return Ok(doc! {"help":format!("help for: autoCompact {AUTO_HELP}"),"ok":1.0});
        }
        crate::operation::set_deadline(req.options(true)?);
        if let Err(active) = self
            .compactor
            .configure(options.enabled.expect("required"), options.settings)
        {
            // A repeat with the same effective settings does not start
            // another pass. Reconfiguration still requires a disable.
            if active != options.settings {
                return Err(Error::bad_value(
                    "Failed to configure auto compact, please double check it is not already enabled. 22: Invalid argument",
                ));
            }
        }
        Ok(doc! {"ok":1.0})
    }
}

// The catalog supplies physical identities, so concurrent drop and recreation
// of a collection cannot redirect a pass to the new collection's keys.
fn ranges(metadata: &Collection) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut ranges = Vec::new();
    let mut add = |kind, namespace| {
        let low = identifier_index::prefix(kind, namespace);
        let high = prefix_successor(&low);
        ranges.push((low, high));
    };
    for kind in [
        1,
        RECORD_GENERATION_KIND,
        RECORD_LOCATOR_KIND,
        RECORD_LOCATOR_ID_KIND,
        COLLECTION_REVISION_KIND,
    ] {
        add(kind, &metadata.id);
    }
    if metadata.sequenced() {
        add(CAPPED_USAGE_KIND, &metadata.id);
    }
    for id in std::iter::once(&metadata.identifier).chain(
        metadata
            .indexes
            .iter()
            .filter(|i| i.build.is_none())
            .map(|i| &i.id),
    ) {
        for kind in [
            identifier_index::NODE_KIND,
            identifier_index::ENTRY_KIND,
            identifier_index::MULTIKEY_KIND,
        ] {
            add(kind, id);
        }
    }
    ranges
}

impl Store {
    fn compact_collection(
        &self,
        collection: &Collection,
        settings: Settings,
        dry_run: bool,
        stopped: impl Fn() -> bool,
    ) -> Result<u64> {
        let usage = self.database.disk_usage(self.table)?;
        let ranges = ranges(collection);
        let size = || -> Result<u64> {
            ranges.iter().try_fold(0u64, |bytes, (start, end)| {
                Ok(bytes.saturating_add(usage.range(start, end)?))
            })
        };
        let threshold = (settings.target_mb as u64).saturating_mul(1024 * 1024);
        let before = size()?;
        if before < threshold || stopped() {
            return Ok(0);
        }
        let mut estimated = 0u64;
        let mut stale = Vec::new();
        for (start, end) in &ranges {
            crate::session_cache::check_interrupt()?;
            if stopped() {
                return Ok(0);
            }
            let bytes = usage.reclaimable(start, end, || {
                !stopped() && crate::session_cache::check_interrupt().is_ok()
            })?;
            crate::session_cache::check_interrupt()?;
            let Some(bytes) = bytes else { return Ok(0) };
            if bytes > 0 {
                estimated = estimated.saturating_add(bytes);
                stale.push((start, end));
            }
        }
        if estimated < threshold {
            return Ok(0);
        }
        if dry_run {
            return Ok(estimated);
        }
        for (start, end) in stale {
            crate::session_cache::check_interrupt()?;
            if stopped() {
                break;
            }
            usage.compact_range(start, end)?;
        }
        crate::session_cache::check_interrupt()?;
        Ok(before.saturating_sub(size()?))
    }
}

struct Pass {
    settings: Settings,
    disabled: AtomicBool,
}

#[derive(Default)]
pub(super) struct Compactor {
    active: Mutex<Option<Arc<Pass>>>,
    wake: std::sync::Condvar,
}

impl Compactor {
    // Report the settings that prevented a new pass while holding the lock.
    fn configure(&self, enabled: bool, settings: Settings) -> std::result::Result<(), Settings> {
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if !enabled {
            if let Some(pass) = active.take() {
                pass.disabled.store(true, Ordering::Release);
            }
        } else if let Some(pass) = active.as_ref() {
            return Err(pass.settings);
        } else {
            *active = Some(Arc::new(Pass {
                settings,
                disabled: AtomicBool::new(false),
            }));
        }
        self.wake.notify_all();
        Ok(())
    }

    fn finished(&self, pass: &Arc<Pass>) {
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if pass.settings.once && active.as_ref().is_some_and(|now| Arc::ptr_eq(now, pass)) {
            *active = None;
        }
    }

    fn next(
        &self,
        previous: Option<&Arc<Pass>>,
        earliest: Instant,
        shutdown: &AtomicBool,
    ) -> Option<Arc<Pass>> {
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        while !shutdown.load(Ordering::Acquire) {
            if let Some(enabled) = active.as_ref() {
                if previous.is_none_or(|last| !Arc::ptr_eq(last, enabled))
                    || Instant::now() >= earliest
                {
                    return Some(Arc::clone(enabled));
                }
            }
            // The server owns the shutdown flag independently of this mutex.
            active = self
                .wake
                .wait_timeout(active, Duration::from_millis(100))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        None
    }
}

impl Store {
    pub(crate) fn maintain_compaction(&self, shutdown: &AtomicBool) -> Result<()> {
        let mut worker = self.attach_worker()?;
        let mut previous = None;
        let mut earliest = Instant::now();
        while let Some(pass) = self.compactor.next(previous.as_ref(), earliest, shutdown) {
            if let Err(error) = self.compact_pass(&mut worker, &pass, shutdown) {
                eprintln!("MongoDB background compaction: {error}");
            }
            self.compactor.finished(&pass);
            previous = Some(pass);
            earliest = Instant::now() + Duration::from_secs(60);
        }
        Ok(())
    }

    fn compact_pass(&self, worker: &mut Worker, pass: &Pass, shutdown: &AtomicBool) -> Result<()> {
        let stopped = || shutdown.load(Ordering::Acquire) || pass.disabled.load(Ordering::Acquire);
        let mut start = vec![0];
        while !stopped() {
            let next = self.transaction(worker, |tx| {
                let Some((key, value)) = tx.inner.scan(tx.table, &start, Some(&[1]), 1)?.pop()
                else {
                    return Ok(None);
                };
                let metadata = Collection::decode(&value)?;
                let split =
                    key[1..].iter().position(|byte| *byte == 0).ok_or_else(|| {
                        Error::new(1, "InternalError", "invalid catalog namespace")
                    })? + 1;
                let database = std::str::from_utf8(&key[1..split])
                    .map_err(|_| Error::new(1, "InternalError", "invalid catalog database"))?;
                let live = tx.database_epoch(database)? == metadata.database_epoch;
                Ok(Some((exclusive_after(&key), live.then_some(metadata))))
            })?;
            let Some((after, collection)) = next else {
                break;
            };
            start = after;
            if let Some(collection) = collection {
                self.compact_collection(&collection, pass.settings, false, stopped)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_auto_compact_commands_reuse_the_active_pass() {
        let store = Store::in_memory().unwrap();
        let enable = doc! {"autoCompact":true, "freeSpaceTargetMB":37, "$db":"admin"};
        store.auto_compact(&enable, None).unwrap();
        let pass = store.compactor.active.lock().unwrap().clone().unwrap();
        let mut retry = enable;
        retry.insert("runOnce", false);
        store.auto_compact(&retry, None).unwrap();
        retry.insert("runOnce", true);
        assert_eq!(store.auto_compact(&retry, None).unwrap_err().code, 2);
        assert!(Arc::ptr_eq(
            &pass,
            store.compactor.active.lock().unwrap().as_ref().unwrap()
        ));
        assert!(!pass.disabled.load(Ordering::Acquire));
        store
            .auto_compact(&doc! {"autoCompact":false, "$db":"admin"}, None)
            .unwrap();
        store.auto_compact(&retry, None).unwrap();
        assert!(pass.disabled.load(Ordering::Acquire));
    }

    #[test]
    fn disabling_then_reenabling_does_not_let_an_old_pass_clear_new_settings() {
        let background = Compactor::default();
        let shutdown = AtomicBool::new(false);
        let settings = Settings {
            target_mb: 1,
            once: true,
        };
        background.configure(true, settings).unwrap();
        let first = background.next(None, Instant::now(), &shutdown).unwrap();
        assert!(background.configure(true, settings).is_err());
        assert!(background.configure(true, Settings::default()).is_err());
        assert!(Arc::ptr_eq(
            &first,
            background.active.lock().unwrap().as_ref().unwrap()
        ));
        background.configure(false, settings).unwrap();
        assert!(first.disabled.load(Ordering::Acquire));
        background.configure(true, settings).unwrap();
        background.finished(&first);
        let second = background.active.lock().unwrap().clone().unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        background.finished(&second);
        assert!(background.active.lock().unwrap().is_none());
    }

    #[test]
    fn background_pass_visits_collections_and_exits_on_shutdown() {
        let store = Store::in_memory().unwrap();
        let mut worker = store.attach_worker().unwrap();
        for name in ["a", "b", "c"] {
            store
                .transaction(&mut worker, |tx| {
                    tx.insert("compact", name, &doc! {"_id":1})
                })
                .unwrap();
        }
        let shutdown = AtomicBool::new(false);
        store
            .compactor
            .configure(
                true,
                Settings {
                    once: true,
                    ..Default::default()
                },
            )
            .unwrap();
        std::thread::scope(|scope| {
            let monitor = scope.spawn(|| store.maintain_compaction(&shutdown));
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut completed = false;
            while Instant::now() < deadline {
                if store.compactor.active.lock().unwrap().is_none() {
                    completed = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            shutdown.store(true, Ordering::Release);
            store.compactor.wake.notify_all();
            monitor.join().unwrap().unwrap();
            assert!(completed);
        });
        for name in ["a", "b", "c"] {
            let row = store
                .transaction(&mut worker, |tx| tx.get("compact", name, &Bson::Int32(1)))
                .unwrap();
            assert_eq!(row, Some(doc! {"_id":1}));
        }
    }

    #[test]
    fn continuous_settings_are_ephemeral() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        store
            .compactor
            .configure(true, Settings::default())
            .unwrap();
        drop(store);
        let reopened = Store::open(directory.path()).unwrap();
        assert!(reopened.compactor.active.lock().unwrap().is_none());
    }
}
