//! Single-owner DDL coordination. The request and the collection's donor
//! metadata commit together. Client waits are independent of the worker,
//! which can reconstruct the queue from the catalog after a restart.
use super::*;
use crate::storage::{routing::invalid, DocumentTransaction};
use bson::DateTime;
use std::{
    collections::BTreeMap,
    sync::{Arc, Condvar, MutexGuard},
    time::Duration,
};

pub(crate) const OPERATIONS: &str = "reshardingOperations";
pub(crate) enum Admission {
    Done(Document),
    Pending(Document),
}

#[derive(Default)]
pub(crate) struct Coordinator {
    jobs: Mutex<BTreeMap<String, Arc<Job>>>,
}
#[derive(Default)]
struct State {
    finishing: bool,
    abort: Option<bool>,
    result: Option<Result<Document>>,
}
struct Job {
    record: Document,
    state: Mutex<State>,
    wake: Condvar,
}
impl Job {
    fn new(record: Document) -> Self {
        let abort = match record.get_str("state") {
            Ok("committing") => Some(false),
            Ok("aborting") => Some(true),
            _ => None,
        };
        Self {
            record,
            state: Mutex::new(State {
                abort,
                ..Default::default()
            }),
            wake: Condvar::new(),
        }
    }

    fn wait(&self) -> Result<Document> {
        self.wait_for_result()?.result.clone().ok_or_else(invalid)?
    }

    fn current_operation(&self, now: DateTime) -> Result<Option<Document>> {
        let record = &self.record;
        if record.get_str("provenance") != Ok("reshardCollection") {
            return Ok(None);
        }
        let phase = {
            let state = self.state.lock().map_err(|_| invalid())?;
            if state.result.is_some() {
                return Ok(None);
            }
            match state.abort {
                Some(true) => "aborting",
                Some(false) => "committing",
                None if state.finishing => "committing",
                None => "applying",
            }
        };
        let id = bson::Uuid::from_bytes(crate::session::uuid(
            "_id",
            record.get("_id").ok_or_else(invalid)?,
        )?);
        let ns = record.get_str("ns").map_err(|_| invalid())?;
        let start = record.get_datetime("startTime").map_err(|_| invalid())?;
        let elapsed = now
            .timestamp_millis()
            .saturating_sub(start.timestamp_millis())
            .max(0);
        let arguments = record.get_document("arguments").map_err(|_| invalid())?;
        let key = arguments.get_document("key").map_err(|_| invalid())?;
        // Expose only the documented command fields. The durable record also
        // carries internal UUIDs, split points and temporary namespaces.
        Ok(Some(doc! {
            "type": "op", "op": "command", "shard": "config", "ns": ns,
            "desc": format!("ReshardingMetricsCoordinatorService {id}"),
            "originatingCommand": {
                "reshardCollection": ns, "key": key, "unique": false, "collation": {"locale": "simple"}
            },
            "coordinatorState": phase,
            "totalOperationTimeElapsedSecs": elapsed / 1000,
            "provenance": "reshardCollection"
        }))
    }

    fn wait_for_result(&self) -> Result<MutexGuard<'_, State>> {
        let mut state = self.state.lock().map_err(|_| invalid())?;
        loop {
            if state.result.is_some() {
                return Ok(state);
            }
            crate::operation::check_wait()?;
            state = self
                .wake
                .wait_timeout(state, Duration::from_millis(25))
                .map_err(|_| invalid())?
                .0;
        }
    }
}

fn absent(name: &str, ns: &str) -> Error {
    Error::new(
        339,
        "NoSuchReshardCollection",
        if name == "commitReshardCollection" {
            format!("Could not find resharding metadata for {ns}")
        } else {
            "Could not find resharding-related metadata that matches the given namespace".to_owned()
        },
    )
}

impl Coordinator {
    pub(crate) fn current_operations(&self) -> Result<Vec<Document>> {
        let jobs: Vec<_> = self.lock()?.values().cloned().collect();
        let now = DateTime::now();
        jobs.iter()
            .filter_map(|job| job.current_operation(now).transpose())
            .collect()
    }

    fn lock(&self) -> Result<MutexGuard<'_, BTreeMap<String, Arc<Job>>>> {
        self.jobs.lock().map_err(|_| invalid())
    }
    pub(crate) fn restore(&self, tx: &mut DocumentTransaction<'_>) -> Result<()> {
        let mut jobs = self.lock()?;
        for record in tx.routing_rows(OPERATIONS, |_| true)? {
            let ns = record.get_str("ns").map_err(|_| invalid())?.to_string();
            if jobs.insert(ns, Arc::new(Job::new(record))).is_some() {
                return Err(invalid());
            }
        }
        Ok(())
    }

    // A follow-up request may commit between the previous worker's catalog
    // transaction and its notification. Only an identical durable operation
    // can share a result. Retiring it must leave any successor in the queue.
    fn publish(jobs: &mut BTreeMap<String, Arc<Job>>, record: Document) -> Result<Arc<Job>> {
        let ns = record.get_str("ns").map_err(|_| invalid())?.to_string();
        let id = record.get("_id").ok_or_else(invalid)?;
        if let Some(job) = jobs
            .get(&ns)
            .filter(|job| job.record.get("_id") == Some(id))
        {
            return Ok(job.clone());
        }
        let job = Arc::new(Job::new(record));
        jobs.insert(ns, job.clone());
        Ok(job)
    }

    fn complete(&self, ns: &str, job: &Arc<Job>, result: Result<Document>) -> Result<()> {
        let mut jobs = self.lock()?;
        let mut state = job.state.lock().map_err(|_| invalid())?;
        state.result = Some(result);
        if jobs
            .get(ns)
            .is_some_and(|current| Arc::ptr_eq(current, job))
        {
            jobs.remove(ns);
        }
        job.wake.notify_all();
        Ok(())
    }

    // Never hold the registry or a storage transaction while waiting on
    // a collection DDL lock. The request's own maxTimeMS remains in force.
    pub(crate) fn wait_ddl(&self, name: &str, cmd: &Document, db: &str) -> Result<()> {
        let namespace = match name {
            "dropDatabase" => None,
            "drop" | "dropIndexes" | "collMod" | "convertToCapped" | "reIndex" => Some(format!(
                "{db}.{}",
                cmd.values()
                    .next()
                    .and_then(Bson::as_str)
                    .unwrap_or_default()
            )),
            "setAllowMigrations"
            | "untrackUnshardedCollection"
            | "repairShardedCollectionChunksHistory"
            | "refineCollectionShardKey"
            | "shardCollection"
            | "renameCollection" => Some(
                cmd.values()
                    .next()
                    .and_then(Bson::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            ),
            _ => return Ok(()),
        };
        let mut targets = Vec::new();
        if let Some(ns) = namespace {
            targets.push(ns);
            if name == "renameCollection" {
                if let Ok(to) = cmd.get_str("to") {
                    targets.push(to.to_owned());
                }
            }
        }
        loop {
            let pending = {
                let jobs = self.lock()?;
                if jobs.is_empty() {
                    return Ok(());
                }
                if targets.is_empty() {
                    jobs.iter()
                        .find(|(ns, _)| {
                            ns.split_once('.')
                                .is_some_and(|(database, _)| database == db)
                        })
                        .map(|(_, job)| job.clone())
                } else {
                    targets.iter().find_map(|ns| {
                        jobs.get(ns)
                            .or_else(|| {
                                let (database, coll) = ns.split_once('.')?;
                                jobs.get(&format!("{database}.{}{coll}", crate::timeseries::PREFIX))
                            })
                            .cloned()
                    })
                }
            };
            let Some(job) = pending else { return Ok(()) };
            // Admission runs before the individual command parser attaches
            // its deadline. Include time spent waiting for the DDL lock.
            crate::operation::set_deadline(crate::read_metadata::deadline(cmd)?);
            drop(job.wait_for_result()?);
        }
    }

    pub(super) fn submit(
        &self,
        store: &Store,
        worker: &mut Worker,
        begin: impl FnOnce(&mut DocumentTransaction<'_>) -> Result<Admission>,
    ) -> Result<Document> {
        // Publish to the queue before another command can observe the
        // committed admission through a coordinator lookup.
        let job = {
            let mut jobs = self.lock()?;
            match store.transaction(worker, begin)? {
                Admission::Done(reply) => return Ok(reply),
                Admission::Pending(record) => Self::publish(&mut jobs, record)?,
            }
        };
        job.wait()
    }

    pub(super) fn control(
        &self,
        store: &Store,
        worker: &mut Worker,
        name: &str,
        ns: &str,
    ) -> Result<Document> {
        let job = {
            let jobs = self.lock()?;
            let physical = store.read_transaction(worker, |tx| {
                let (db, coll) = ns.split_once('.').unwrap_or((ns, ""));
                let c = physical_name(tx, db, coll)?;
                let row = tx.routing_entry(db, &c)?.ok_or_else(|| {
                    Error::new(
                        26,
                        "NamespaceNotFound",
                        format!("collection {ns} not found"),
                    )
                })?;
                Ok(row.get_str("_id").map_err(|_| invalid())?.to_string())
            })?;
            let Some(job) = jobs.get(&physical).cloned() else {
                if name == "cleanupReshardCollection" {
                    return Ok(doc! {"ok":1.0});
                }
                return Err(absent(name, ns));
            };
            let mut state = job.state.lock().map_err(|_| invalid())?;
            if state.finishing || state.result.is_some() || state.abort.is_some() {
                return Err(absent(name, ns));
            }
            let source = job.record.get_str("provenance").map_err(|_| invalid())?;
            let expected = match name {
                "abortReshardCollection" => Some("reshardCollection"),
                "abortUnshardCollection" => Some("unshardCollection"),
                "abortMoveCollection" => Some("moveCollection"),
                _ => None,
            };
            if expected.is_some_and(|purpose| source != purpose) {
                return Err(Error::new(
                    20,
                    "IllegalOperation",
                    "Could not find in-progress resharding operation with matching provenance",
                ));
            }
            let abort = name != "commitReshardCollection";
            let mut revised = job.record.clone();
            revised.insert("state", if abort { "aborting" } else { "committing" });
            store.transaction(worker, |tx| tx.update_routing_row(OPERATIONS, &revised))?;
            state.abort = Some(abort);
            drop(state);
            // The waiting clients keep the same completion promise.
            job
        };
        if name != "commitReshardCollection" {
            match job.wait() {
                Ok(_) => return Err(absent(name, ns)),
                Err(e) if e.code == 341 => (),
                Err(e) => return Err(e),
            }
        }
        Ok(doc! {"ok":1.0})
    }

    pub(crate) fn tick(&self, store: &Store, worker: &mut Worker) -> Result<()> {
        let work = {
            let jobs = self.lock()?;
            if jobs.is_empty() {
                return Ok(());
            }
            let now = DateTime::now();
            let mut work = Vec::new();
            for (ns, job) in jobs.iter() {
                let mut state = job.state.lock().map_err(|_| invalid())?;
                let ready = *job.record.get_datetime("readyAt").map_err(|_| invalid())?;
                if !state.finishing && (state.abort.is_some() || now >= ready) {
                    state.finishing = true;
                    work.push((ns.clone(), job.clone(), state.abort.unwrap_or(false)));
                }
            }
            work
        };
        for (ns, job, abort) in work {
            let result = if abort {
                Err(Error::new(341, "ReshardCollectionAborted", "aborted"))
            } else {
                store.transaction(worker, |tx| tx.finish_replacement(&job.record))
            };
            if let Err(error) = &result {
                // A failed installation rolls back both the UUID change and
                // index work. Retire its request separately, or leave the
                // durable marker for a later retry after a term change.
                if let Err(cleanup) =
                    store.transaction(worker, |tx| tx.abort_replacement(&job.record))
                {
                    let mut state = job.state.lock().map_err(|_| invalid())?;
                    state.finishing = false;
                    if !matches!(error.code, 10107 | 11600 | 11602) {
                        state.abort = Some(true);
                    }
                    eprintln!("failed to retire collection placement request: {cleanup}");
                    continue;
                }
            }
            self.complete(&ns, &job, result)?;
        }
        Ok(())
    }
}

fn physical_name(tx: &mut DocumentTransaction<'_>, db: &str, coll: &str) -> Result<String> {
    if !coll.is_empty() && tx.physical_bucket_exists(db, coll)? {
        Ok(format!("{}{coll}", crate::timeseries::PREFIX))
    } else {
        Ok(coll.to_owned())
    }
}

pub(super) struct Command<'a> {
    name: &'a str,
    ns: &'a str,
    to: Option<&'a str>,
}
impl<'a> Command<'a> {
    pub fn parse(cmd: &'a Document, name: &'a str) -> Result<Self> {
        if !matches!(name, "abortMoveCollection" | "abortUnshardCollection") {
            let mut fields = vec![name, "help", "readConcern", "writeConcern", "maxTimeMS"];
            if name == "unshardCollection" {
                fields.push("toShard");
            }
            crate::ddl_request::fields(cmd, name, &fields)?;
        }
        let ns = placement::namespace(cmd, name, name)?;
        let to = if name == "unshardCollection" {
            cmd.get("toShard")
                .filter(|v| !matches!(v, Bson::Null | Bson::Undefined))
                .map(|_| string(cmd, name, "toShard"))
                .transpose()?
        } else {
            None
        };
        Ok(Self { name, ns, to })
    }

    pub fn execute(&self, node: &Node, store: &Store, worker: &mut Worker) -> Result<Document> {
        if self.name == "abortMoveCollection" {
            if let Some(peer) = node.shard_peer.as_ref().filter(|p| !p.config) {
                if peer.abort_move(self.ns)? {
                    return Ok(doc! {"ok":1.0});
                }
            }
        }
        if self.name != "unshardCollection" {
            return node.replacements.control(store, worker, self.name, self.ns);
        }
        node.replacements.submit(store,worker,|tx|{
            let (db,logical)=placement::ddl_target(tx,self.ns)?;
            let name=physical_name(tx,db,logical)?;
            let row=tx.routing_entry(db,&name)?.ok_or_else(||Error::new(26,"NamespaceNotFound",format!("Expected collection {} to be tracked",self.ns)))?;
            if row.get_bool("unsplittable")==Ok(true){
                if self.to.is_some_and(|shard|shard!="config"){
                    return Err(Error::new(118,"NamespaceNotSharded","Collection is already unsharded. Call moveCollection to move this collection to a different shard."));
                }
                return Ok(Admission::Done(doc!{"ok":1.0}));
            }
            let mut arguments=Document::new();
            if let Some(to)=self.to{arguments.insert("toShard",to);}
            if let Some(same)=tx.repeat_replacement(&row,self.name,&arguments)?{
                return Ok(same);
            }
            if let Some(to)=self.to{
                if !placement::local_shard(tx,to)?{
                    return Err(Error::new(70,"ShardNotFound",format!("Shard {to} not found")));
                }
            }
            tx.begin_unshard(row,arguments,node.limits.reshard_millis())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resharding_coordinator_snapshot_tracks_the_live_decision() {
        let ns = "data.events";
        let registry = Coordinator::default();
        let key = doc! {"region":1, "seq":1};
        let record = doc! {
            "_id":bson::Uuid::new(), "ns":ns, "provenance":"reshardCollection",
            "startTime":DateTime::from_millis(3000), "sourceUUID":bson::Uuid::new(),
            "arguments":{"key":&key, "zones":[], "collectionUUID":bson::Uuid::new()}
        };
        let job = Coordinator::publish(&mut registry.lock().unwrap(), record.clone()).unwrap();
        let row = job
            .current_operation(DateTime::from_millis(5999))
            .unwrap()
            .unwrap();
        assert_eq!(row.get_i64("totalOperationTimeElapsedSecs"), Ok(2));
        assert_eq!(row.get_str("coordinatorState"), Ok("applying"));
        assert!(!row.contains_key("sourceUUID"));
        let command = row.get_document("originatingCommand").unwrap();
        assert_eq!(command.get_document("key"), Ok(&key));
        assert!(!command.contains_key("collectionUUID"));
        assert!(!command.contains_key("zones"));
        job.state.lock().unwrap().abort = Some(true);
        let rows = registry.current_operations().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].get_str("coordinatorState"), Ok("aborting"));
        registry
            .complete(ns, &job, Err(Error::bad_value("cancelled")))
            .unwrap();
        assert!(registry.current_operations().unwrap().is_empty());
        assert!(job.current_operation(DateTime::now()).unwrap().is_none());

        let mut restored = record;
        restored.insert("state", "committing");
        let row = Job::new(restored)
            .current_operation(DateTime::from_millis(0))
            .unwrap()
            .unwrap();
        assert_eq!(row.get_i64("totalOperationTimeElapsedSecs"), Ok(0));
        assert_eq!(row.get_str("coordinatorState"), Ok("committing"));
    }

    #[test]
    fn completion_notifies_only_the_matching_operation() {
        let registry = Coordinator::default();
        let ns = "db.events";
        let old = doc! {"ns":ns,"_id":1};
        let new = doc! {"ns":ns,"_id":2};
        let (first, retry, next) = {
            let mut queue = registry.lock().unwrap();
            (
                Coordinator::publish(&mut queue, old.clone()).unwrap(),
                Coordinator::publish(&mut queue, old).unwrap(),
                Coordinator::publish(&mut queue, new).unwrap(),
            )
        };
        assert!(Arc::ptr_eq(&first, &retry));
        assert!(!Arc::ptr_eq(&first, &next));
        registry
            .complete(ns, &first, Err(Error::bad_value("old")))
            .unwrap();
        assert_eq!(retry.wait().unwrap_err().code, 2);
        assert!(Arc::ptr_eq(&registry.lock().unwrap()[ns], &next));
        assert!(next.state.lock().unwrap().result.is_none());
        registry.complete(ns, &next, Ok(doc! {"ok":1.0})).unwrap();
        assert!(registry.lock().unwrap().is_empty());
        assert!(next.wait().is_ok());
    }
}
