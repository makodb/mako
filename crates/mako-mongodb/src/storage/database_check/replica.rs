//! Voters verify a replicated dbCheck batch from their own historical
//! snapshot. Only the oplog and its high water mark replicate. The health
//! row and the cursor that acknowledges it commit together in local storage.
use super::*;
use crate::storage::{document_key, journal::address};

const HEAD: &[u8] = b"\x10dbcheck-head";
const SEEN: &[u8] = b"\x10dbcheck-seen";

fn invalid() -> Error {
    Error::new(1, "InternalError", "invalid replicated dbCheck record")
}

fn id(doc: &Document, key: &str) -> Result<Uuid> {
    crate::session::uuid(key, doc.get(key).ok_or_else(invalid)?).map(Uuid::from_bytes)
}

fn stamp(tx: &mut DocumentTransaction<'_>, key: &[u8]) -> Result<Option<Timestamp>> {
    tx.inner
        .get_read_only(tx.table, key)?
        .map(|v| {
            crate::codec::decode(&v)?
                .get_timestamp("ts")
                .map_err(|_| invalid())
        })
        .transpose()
}

pub(super) fn announce(tx: &mut DocumentTransaction<'_>, at: Timestamp) -> Result<()> {
    tx.inner
        .put(tx.table, HEAD, &crate::codec::encode(&doc! {"ts":at})?)?;
    Ok(())
}

#[derive(Default)]
pub(super) struct Progress {
    position: Option<u64>,
    through: Option<Timestamp>,
    ordinal: usize,
}

impl Progress {
    pub(super) fn published(&mut self, at: Timestamp, group: bool) {
        if group {
            self.through = Some(at);
        }
    }

    pub(super) fn checkpoint(&self, tx: &mut DocumentTransaction<'_>) -> Result<()> {
        if let Some(at) = self.through {
            tx.inner
                .put(tx.table, SEEN, &crate::codec::encode(&doc! {"ts":at})?)?;
        }
        Ok(())
    }
}

impl Runner<'_> {
    pub(super) fn consume(&mut self) -> Result<()> {
        let (Some(group), Some(local), Some(worker)) = (
            self.store.group(),
            self.store.member_local(),
            self.private.as_mut(),
        ) else {
            return Ok(());
        };
        if !self
            .store
            .replica
            .get()
            .is_some_and(|node| node.initialized())
        {
            return Ok(());
        }
        let position = group.status().applied.index;
        if self.progress.position == Some(position) {
            return Ok(());
        }
        if self.progress.position.is_none() && self.progress.through.is_none() {
            self.progress.through = local.read_transaction(worker, |tx| stamp(tx, SEEN))?;
        }
        let mut more = true;
        while more && !self.shutdown.load(Ordering::Acquire) {
            let mut through = self.progress.through;
            let mut entries = Vec::new();
            more = false;
            self.store.read_transaction(&mut self.worker, |tx| {
                let head = stamp(tx, HEAD)?;
                if head <= through {
                    through = through.max(tx.restore_replica_time()?);
                    return Ok(());
                }
                let log = tx
                    .catalog_entry("local", crate::replica::OPLOG)?
                    .ok_or_else(invalid)?;
                let after = through.map(|t| document_key(&log.id, &address(t)));
                let mut bytes = 0;
                let mut problem = None;
                tx.visit_natural(&log, after.as_deref(), false, |_, raw| {
                    let Ok(entry) = bson::RawDocument::from_bytes(raw) else {
                        problem = Some(invalid());
                        return false;
                    };
                    let Ok(at) = entry.get_timestamp("ts") else {
                        problem = Some(invalid());
                        return false;
                    };
                    if Some(at) > head {
                        return false;
                    }
                    through = Some(at);
                    if entry.get_str("op") == Ok("c")
                        && entry
                            .get_document("o")
                            .is_ok_and(|o| o.get_str("dbCheck").is_ok())
                    {
                        match crate::codec::decode(raw) {
                            Ok(row) => entries.push((at, row)),
                            Err(err) => {
                                problem = Some(err);
                                return false;
                            }
                        }
                    }
                    bytes += raw.len();
                    more = Some(at) < head;
                    more && entries.len() < 64 && bytes < 4 * 1024 * 1024
                })?;
                if let Some(error) = problem {
                    return Err(error);
                }
                if !more {
                    through = head;
                }
                Ok(())
            })?;
            for (at, entry) in entries {
                let before = self.progress.through.replace(at);
                if let Err(err) = self.verify_entry(at, &entry) {
                    self.progress.through = before;
                    return Err(err);
                }
            }
            self.progress.through = through;
        }
        self.progress.position = Some(position);
        Ok(())
    }

    fn verify_entry(&mut self, at: Timestamp, entry: &Document) -> Result<()> {
        let body = entry.get_document("o").map_err(|_| invalid())?;
        let ns = body.get_str("dbCheck").map_err(|_| invalid())?;
        let parameters = body.get_document("secondaryIndexCheckParameters").ok();
        match body.get_str("type").map_err(|_| invalid())? {
            phase @ ("start" | "stop") => {
                let op = if phase == "start" {
                    "dbCheckStart"
                } else {
                    "dbCheckStop"
                };
                self.progress.ordinal = 0;
                let target = parameters
                    .map(|_| id(body, "uuid").map(|uuid| (ns, uuid)))
                    .transpose()?;
                self.health(
                    target,
                    op,
                    "info",
                    "",
                    parameters.map(|p| doc! {"dbCheckParameters":p}),
                )
            }
            "batch" => {
                let (db, name) = ns.split_once('.').ok_or_else(invalid)?;
                let target = CollectionId {
                    name: name.into(),
                    uuid: id(entry, "ui")?,
                };
                let options = verification_options(body, parameters)?;
                let check = Check {
                    db: db.into(),
                    targets: vec![],
                    single: parameters.is_some(),
                    options,
                };
                let read_at = body.get_timestamp("readTimestamp").map_err(|_| invalid())?;
                let expected = body.get_str("md5").map_err(|_| invalid())?;
                let optime = doc! {"ts":at,"t":entry.get_i64("t").map_err(|_|invalid())?};
                self.progress.ordinal += 1;
                let log = body.get_bool("logBatchToHealthLog").unwrap_or_else(|_| {
                    self.progress
                        .ordinal
                        .is_multiple_of(self.limits.check_log_interval())
                });
                let batch_id = if check.single {
                    id(body, "batchId")?
                } else {
                    Uuid::new()
                };
                let point = match self.store.read_point(&mut self.worker, Some(read_at)) {
                    Ok(point) => point,
                    Err(err) => return self.log_failure(&check, &target, &err),
                };
                self.worker.attach_batch(self.store.batch_at(point));
                let result = self.store.read_transaction(&mut self.worker, |tx| {
                    tx.check_batch(&check, &target, &Position::default(), self.shutdown)
                });
                self.worker.take_batch();
                if let Ok(batch) = &result {
                    self.log_warnings(&check, &target, batch)?;
                }
                match result {
                    Ok(batch) if log || batch.hash != expected => {
                        self.batch_result(&check, &target, &batch, batch_id, optime, expected)
                    }
                    Ok(_) => Ok(()),
                    Err(err) => self.log_failure(&check, &target, &err),
                }
            }
            _ => Err(invalid()),
        }
    }
}

fn verification_options(body: &Document, parameters: Option<&Document>) -> Result<Options> {
    // The primary already chose the interval. The verifier must not apply
    // a second document, size or elapsed-time limit to that interval.
    let mut options = Options {
        docs: u64::MAX,
        time: Duration::MAX,
        ..Default::default()
    };
    if let Some(params) = parameters {
        options.mode = match params.get_str("validateMode") {
            Ok("dataConsistency") => Mode::Data,
            Ok("dataConsistencyAndMissingIndexKeysCheck") => Mode::Missing,
            Ok("extraIndexKeysCheck") => Mode::Extra,
            _ => return Err(invalid()),
        };
        options.index = params
            .get_str("secondaryIndex")
            .map_err(|_| invalid())?
            .into();
        options.skip_lookup = params
            .get_bool("skipLookupForExtraKeys")
            .map_err(|_| invalid())?;
        options.validation = match params.get_str("bsonValidateMode") {
            Ok("kDefault") => "kDefault",
            Ok("kExtended") => "kExtended",
            Ok("kFull") => "kFull",
            _ => return Err(invalid()),
        };
        options.start = Some(
            body.get_document("batchStart")
                .map_err(|_| invalid())?
                .clone(),
        );
        options.end = Some(
            body.get_document("batchEnd")
                .map_err(|_| invalid())?
                .clone(),
        );
    } else {
        options.start = Some(doc! {"_id":body.get("minKey").ok_or_else(invalid)?.clone()});
        options.end = Some(doc! {"_id":body.get("maxKey").ok_or_else(invalid)?.clone()});
    }
    Ok(options)
}
