//! Database profiling settings belong to a running server. Only the capped
//! history and its collection options survive restart.
use crate::{
    administrative::Request,
    ddl_request::{missing, unknown, wrong_types},
    error::{Error, Result},
    operation, request_metadata,
    storage::{Store, Worker},
};
use bson::{doc, Bson, Document};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

mod filter;
mod history;
#[cfg(test)]
mod tests;
use filter::Filter;

pub(crate) const COLLECTION: &str = "system.profile";
const NOTE:&str = "When a filter expression is set, slowms and sampleRate are not used for profiling and slow-query log lines.";

#[derive(Default)]
pub(crate) struct Profiler {
    enabled: AtomicBool,
    // Serialize settings changes with catalog creation/drop. Readers take
    // only the settings mutex, never the DDL mutex or a storage lock.
    change: Mutex<()>,
    settings: Mutex<Settings>,
}

#[derive(Default, Clone)]
struct Database {
    level: i32,
    collection: [u8; 12],
    filter: Option<Arc<Filter>>,
}

struct Settings {
    slow: i32,
    rate: f64,
    databases: HashMap<String, Database>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            slow: 100,
            rate: 1.0,
            databases: HashMap::new(),
        }
    }
}

fn poisoned<T>(_: std::sync::PoisonError<T>) -> Error {
    Error::new(1, "InternalError", "profiler settings are poisoned")
}

struct Change {
    level: i64,
    slow: Option<i32>,
    rate: Option<f64>,
    filter: Option<Option<Arc<Filter>>>,
}

fn number(value: &Bson, path: &str) -> Result<f64> {
    crate::arithmetic::as_double(value)
        .ok_or_else(|| wrong_types(path, value, "long, decimal, double, int"))
}

fn integer(value: &Bson, path: &str) -> Result<i64> {
    if let Bson::Int64(n) = value {
        return Ok(*n);
    }
    let n = number(value, path)?;
    Ok(if matches!(value, Bson::Decimal128(_)) {
        n.round_ties_even()
    } else {
        n
    } as i64)
}

impl Change {
    fn parse(req: &Request<'_>) -> Result<Self> {
        let mut slow = None;
        let mut rate = None;
        let mut filter = None;
        let mut seen = HashSet::new();
        for f in &req.fields.0[1..] {
            let v = f.value.as_ref();
            match f.name.as_str() {
                Some("slowms" | "sampleRate") if f.is_null() => continue,
                Some("slowms") => slow = Some(integer(v, "profile.slowms")? as i32),
                Some("sampleRate") => {
                    let x = number(v, "profile.sampleRate")?;
                    rate = Some(if x.is_nan() {
                        0.0
                    } else if matches!(v, Bson::Decimal128(_)) {
                        // Decimal conversion on the pinned reference clamps
                        // the lower endpoint to the smallest normal double.
                        x.max(f64::MIN_POSITIVE)
                    } else {
                        x
                    });
                }
                Some("filter") => {
                    filter = Some(match v {
                        Bson::Document(d) => Some(d),
                        _ if v.as_str() == Some("unset") => None,
                        _ => {
                            return Err(Error::bad_value(
                                "Expected an object, or the string 'unset'.",
                            ))
                        }
                    })
                }
                Some(key) if request_metadata::FIELDS.contains(&key) => continue,
                _ => return Err(unknown("profile", &f.name)),
            }
            f.check_duplicate(&mut seen, "profile")?;
        }
        let first = &req.fields.0[0];
        if first.is_null() {
            return Err(missing("profile.profile"));
        }
        let level = integer(&first.value, "profile.profile")?;
        if rate.is_some_and(|x| !(0.0..=1.0).contains(&x)) {
            return Err(Error::bad_value(
                "'sampleRate' must be between 0.0 and 1.0 inclusive",
            ));
        }
        let filter = match filter {
            Some(Some(value)) => Some(Some(Arc::new(Filter::parse(value)?))),
            Some(None) => Some(None),
            None => None,
        };
        Ok(Self {
            level,
            slow,
            rate,
            filter,
        })
    }
}

pub(crate) fn execute(
    command: &Document,
    req: &Request<'_>,
    help: &str,
    backend: Option<(&crate::document::Engine, &mut Worker)>,
) -> Result<Document> {
    if req.help_requested()? {
        return Ok(doc! {"help":format!("help for: profile {help}"),"ok":1.0});
    }
    operation::set_deadline(req.options(false)?);
    let change = Change::parse(req)?;
    let database = command.get_str("$db").map_err(|_| missing("request.$db"))?;
    let (engine, worker) =
        backend.ok_or_else(|| Error::unsupported("profile requires a document engine"))?;
    let (profiler, store) = engine.profiling();
    profiler.apply(store, worker, database, change)
}

impl Profiler {
    fn apply(
        &self,
        store: &Store,
        worker: &mut Worker,
        database: &str,
        change: Change,
    ) -> Result<Document> {
        let _guard = self.change.lock().map_err(poisoned)?;
        let mut next = self
            .settings
            .lock()
            .map_err(poisoned)?
            .databases
            .get(database)
            .cloned()
            .unwrap_or_default();
        let was = next.level;
        let old_filter = next.filter.clone();
        if let Some(filter) = &change.filter {
            next.filter = filter.clone();
        }
        if (0..=2).contains(&change.level) {
            next.level = change.level as i32;
            if next.level > 0 && was == 0 {
                next.collection = store.transaction(worker, |tx| tx.enable_profiler(database))?;
            }
        }
        let mut settings = self.settings.lock().map_err(poisoned)?;
        let mut reply = doc! {"was":was,"slowms":settings.slow,"sampleRate":settings.rate};
        // Report the previous filter, but explain its effect on any
        // request that reads, installs or explicitly removes a filter.
        if let Some(filter) = &old_filter {
            reply.insert("filter", filter.serialized.clone());
        }
        if old_filter.is_some() || change.filter.is_some() {
            reply.insert("note", NOTE);
        }
        if let Some(slow) = change.slow {
            settings.slow = slow
        }
        if let Some(rate) = change.rate {
            settings.rate = rate
        }
        if next.level > 0 || next.filter.is_some() {
            settings.databases.insert(database.to_owned(), next);
        } else {
            settings.databases.remove(database);
        }
        self.refresh(&settings);
        reply.insert("ok", 1.0);
        Ok(reply)
    }

    fn refresh(&self, settings: &Settings) {
        self.enabled.store(
            settings.databases.values().any(|v| v.level > 0),
            Ordering::Release,
        )
    }

    pub(crate) fn drop_database<T>(
        &self,
        name: &str,
        drop: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let _guard = self.change.lock().map_err(poisoned)?;
        let result = drop()?;
        let mut settings = self.settings.lock().map_err(poisoned)?;
        settings.databases.remove(name);
        self.refresh(&settings);
        Ok(result)
    }

    pub(crate) fn drop_collection<T>(
        &self,
        database: &str,
        collection: &str,
        drop: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        if collection != COLLECTION {
            return drop();
        }
        let _guard = self.change.lock().map_err(poisoned)?;
        if self
            .settings
            .lock()
            .map_err(poisoned)?
            .databases
            .get(database)
            .is_some_and(|s| s.level != 0)
        {
            return Err(Error::new(
                20,
                "IllegalOperation",
                "turn off profiling before dropping system.profile collection",
            ));
        }
        drop()
    }
}

pub(crate) fn writable(database: &str, collection: &str) -> Result<()> {
    if collection == COLLECTION {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            format!("cannot write to {database}.{collection}"),
        ));
    }
    Ok(())
}
