//! Serialize dbCheck runs on a maintenance worker. Collection UUIDs are
//! captured at admission and checked again for each bounded read.
use super::{DocumentTransaction, Store, Worker};
use crate::{
    error::{Error, Result},
    operation::Background,
    parameters::Limits,
};
use bson::{doc, Bson, DateTime, Document, Timestamp, Uuid};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        Condvar, Mutex,
    },
    time::{Duration, Instant},
};

mod conformance;
mod log;
mod replica;
mod request;
mod scan;
#[cfg(test)]
mod tests;
pub(crate) use request::{execute, HELP};
use scan::{Batch, Position};

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum Mode {
    #[default]
    Data,
    Missing,
    Extra,
}

struct Options {
    docs: u64,
    time: Duration,
    count: u64,
    size: u64,
    snapshot: bool,
    mode: Mode,
    index: String,
    skip_lookup: bool,
    validation: &'static str,
    concern: Option<Document>,
    start: Option<Document>,
    end: Option<Document>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            docs: 5000,
            time: Duration::from_secs(1),
            count: i64::MAX as u64,
            size: i64::MAX as u64,
            snapshot: true,
            mode: Mode::Data,
            index: String::new(),
            skip_lookup: false,
            validation: "kDefault",
            concern: None,
            start: None,
            end: None,
        }
    }
}

impl Options {
    fn parameters(&self) -> Document {
        let mode = match self.mode {
            Mode::Data => "dataConsistency",
            Mode::Missing => "dataConsistencyAndMissingIndexKeysCheck",
            Mode::Extra => "extraIndexKeysCheck",
        };
        doc! {"validateMode":mode, "secondaryIndex":&self.index, "skipLookupForExtraKeys":self.skip_lookup,
        "bsonValidateMode":self.validation}
    }
}

struct CollectionId {
    name: String,
    uuid: Uuid,
}

struct Check {
    db: String,
    targets: Vec<CollectionId>,
    single: bool,
    options: Options,
}

impl Check {
    fn ns(&self, target: &CollectionId) -> String {
        format!("{}.{}", self.db, target.name)
    }

    fn summary(&self, target: &CollectionId) -> Document {
        let options = &self.options;
        let mut info = doc! {"dbcheck":self.ns(target),"uuid":target.uuid};
        if self.single {
            info.insert("secondaryIndexCheckParameters", options.parameters());
        }
        let field = if options.mode == Mode::Extra {
            options.index.as_str()
        } else {
            "_id"
        };
        let start = options
            .start
            .clone()
            .unwrap_or_else(|| doc! {field:Bson::MinKey});
        let end = options
            .end
            .clone()
            .unwrap_or_else(|| doc! {field:Bson::MaxKey});
        info.extend(doc! {"start":start,"end":end,"maxDocsPerBatch":options.docs as i64,
            "maxBatchTimeMillis":options.time.as_millis() as i64,"maxCount":options.count as i64,
            "maxSize":options.size as i64,"writeConcern":options.concern.clone().unwrap_or_else(||doc!{"w":1,"wtimeout":0})});
        info
    }
}

struct Job {
    check: Check,
    operation: Background,
}

#[derive(Default)]
pub(super) struct Queue {
    state: Mutex<Pending>,
    ready: Condvar,
}

#[derive(Default)]
struct Pending {
    current: Option<Document>,
    waiting: VecDeque<Job>,
    // Coalesce repeated reports during sustained overload. Never let an
    // error describing the queue create a second unbounded queue.
    overflow: Option<Document>,
}

fn poisoned<T>(_: std::sync::PoisonError<T>) -> Error {
    Error::new(1, "InternalError", "dbCheck queue poisoned")
}

impl Queue {
    fn submit(&self, request: Check, capacity: usize) -> Result<()> {
        let mut state = self.state.lock().map_err(poisoned)?;
        if state.waiting.len() + usize::from(state.current.is_some()) >= capacity {
            if state.overflow.is_none() {
                let queued: Vec<_> = state
                    .current
                    .iter()
                    .cloned()
                    .chain(
                        state
                            .waiting
                            .iter()
                            .map(|job| job.check.summary(&job.check.targets[0])),
                    )
                    .collect();
                let mut data = doc! {"dbCheckQueue":queued};
                if request.single {
                    data.insert("dbCheckParameters", request.options.parameters());
                }
                state.overflow = Some(data);
            }
        } else {
            let operation = Background::register("dbCheck")?;
            state.waiting.push_back(Job {
                check: request,
                operation,
            });
        }
        self.ready.notify_one();
        Ok(())
    }
}

struct Runner<'a> {
    store: &'a Store,
    worker: Worker,
    private: Option<Worker>,
    progress: replica::Progress,
    shutdown: &'a AtomicBool,
    limits: &'a Limits,
}

impl Store {
    pub(crate) fn maintain_checks(&self, limits: &Limits, shutdown: &AtomicBool) -> Result<()> {
        let mut runner = Runner {
            store: self,
            worker: self.attach_worker()?,
            progress: replica::Progress::default(),
            private: self
                .member_local()
                .map(|store| store.attach_worker())
                .transpose()?,
            shutdown,
            limits,
        };
        while !shutdown.load(Ordering::Acquire) {
            if let Err(error) = runner.consume() {
                if !shutdown.load(Ordering::Acquire) {
                    eprintln!("MongoDB dbCheck oplog read failed: {error}");
                }
            }
            let queue = &self.checks;
            let mut state = queue.state.lock().map_err(poisoned)?;
            let Some(Job { check, operation }) = state.waiting.pop_front() else {
                drop(
                    queue
                        .ready
                        .wait_timeout(state, Duration::from_millis(100))
                        .map_err(poisoned)?,
                );
                continue;
            };
            state.current = Some(check.summary(&check.targets[0]));
            drop(state);
            let _scope = self.replica.get().map(crate::replica::Scope::enter);
            let _activity = operation.enter();
            let result = runner.execute(&check, &operation);
            queue.state.lock().map_err(poisoned)?.current = None;
            if let Err(err) = result {
                if !shutdown.load(Ordering::Acquire) {
                    eprintln!("MongoDB dbCheck failed: {err}");
                }
            }
        }
        Ok(())
    }
}

impl Runner<'_> {
    fn execute(&mut self, check: &Check, operation: &Background) -> Result<()> {
        crate::operation::check_wait()?;
        self.marker(check, true)?;
        let result = check
            .targets
            .iter()
            .try_for_each(|target| self.collection(check, target, operation));
        let end = self.marker(check, false);
        result.and(end)
    }

    fn collection(
        &mut self,
        check: &Check,
        target: &CollectionId,
        operation: &Background,
    ) -> Result<()> {
        let mut position = Position::default();
        let mut ordinal = 0;
        let mut count = 0;
        let mut bytes = 0;
        let options = &check.options;
        let total = if options.mode == Mode::Extra {
            None
        } else {
            Some(self.store.read_transaction(&mut self.worker, |tx| {
                tx.identifier_record_count(&check.db, &target.name)
            })? as u64)
        };
        operation.scan(check.ns(target), check.summary(target), total)?;
        loop {
            crate::operation::check_wait()?;
            if self.shutdown.load(Ordering::Acquire) {
                return Err(Error::new(
                    11600,
                    "InterruptedAtShutdown",
                    "dbCheck interrupted by shutdown",
                ));
            }
            if self
                .store
                .replica
                .get()
                .is_some_and(|node| !node.writable_primary())
            {
                return Err(Error::new(
                    189,
                    "PrimarySteppedDown",
                    "primary changed during dbCheck",
                ));
            }
            let started = Instant::now();
            let batch = self.store.read_transaction(&mut self.worker, |tx| {
                tx.check_batch(check, target, &position, self.shutdown)
            });
            let batch = match batch {
                Ok(batch) => batch,
                Err(err) => return self.log_failure(check, target, &err),
            };
            ordinal += 1usize;
            if !self.publish_batch(
                check,
                target,
                &batch,
                ordinal == 1,
                ordinal.is_multiple_of(self.limits.check_log_interval()),
            )? {
                break;
            }
            bytes += batch.bytes;
            count += batch.count;
            operation.advance(count)?;
            let Some(next) = batch.next else { break };
            if count >= options.count || bytes >= options.size {
                break;
            }
            position = next;
            let rate = self.limits.check_bytes_per_sec();
            if rate > 0 {
                let interval = Duration::from_secs_f64(batch.bytes as f64 / rate as f64);
                while !self.shutdown.load(Ordering::Acquire) {
                    crate::operation::check_wait()?;
                    let remaining = interval.saturating_sub(started.elapsed());
                    if remaining.is_zero() {
                        break;
                    }
                    std::thread::sleep(remaining.min(Duration::from_millis(20)));
                }
            }
        }
        Ok(())
    }
}
