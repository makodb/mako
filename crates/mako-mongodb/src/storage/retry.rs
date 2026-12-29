//! Persist the session watermark and statement results in the same native
//! write as the user data. Only the latest transaction number can recover
//! replies. A change of number retires slots that are no longer reachable.
use super::*;
use crate::{replica::participant::Attempt, session::Id};

const SESSION: u8 = 17;
pub(super) const STATEMENT: u8 = 18;

fn key(id: &Id) -> Result<Vec<u8>> {
    let mut key = vec![SESSION];
    key.extend(crate::codec::encode(&id.to_document())?);
    Ok(key)
}

// Never reuse a retired prefix. A driver may reuse an expired lsid and
// number while a previous incarnation's (potentially large) replies drain.
fn statement_key(namespace: ObjectId, index: i32) -> Vec<u8> {
    let mut key = identifier_index::prefix(STATEMENT, &namespace.bytes());
    key.extend(index.to_be_bytes());
    key
}

fn corrupt() -> Error {
    Error::new(1, "InternalError", "invalid transaction history")
}

impl Store {
    /// Run after the session cache refresh. Scan just the small authoritative
    /// headers, never the user-editable mirror or the statement payloads.
    /// A crash before the first session refresh can leave no TTL row at all.
    pub(crate) fn reap_transactions(
        &self,
        worker: &mut Worker,
        until: bson::DateTime,
        check: impl Fn() -> Result<()>,
        active: impl Fn(&Id) -> Result<bool>,
    ) -> Result<()> {
        let Some(node) = self
            .replica
            .get()
            .filter(|n| n.writable_primary() && n.shard_peer.is_none())
        else {
            return Ok(());
        };
        let _term = crate::replica::Scope::enter(node);
        let mut start = vec![SESSION];
        loop {
            check()?;
            let page = self.read_transaction(worker, |tx| {
                Ok(tx.inner.scan(tx.table, &start, Some(&[SESSION + 1]), 64)?)
            })?;
            let Some((last, _)) = page.last() else {
                return Ok(());
            };
            start = exclusive_after(last);
            for (header, bytes) in page {
                let row = decode_document(bytes.clone())?;
                if *row.get_datetime("lastWriteDate").map_err(|_| corrupt())? > until {
                    continue;
                }
                check()?;
                let id = Id::parse_at(row.get("_id").ok_or_else(corrupt)?, "_id")?;
                if key(&id)? != header {
                    return Err(corrupt());
                }
                let parent = id.parent();
                self.transaction(worker, |tx| {
                    // A recent use, a concurrent write or a live parent
                    // session protects all of this incarnation's results.
                    node.check_writable_term()?;
                    if tx.inner.get(tx.table, &header)?.as_ref() != Some(&bytes)
                        || tx
                            .get("config", "system.sessions", &parent.to_document().into())?
                            .is_some()
                        || node.participants.contains(&id)?
                        || active(&parent)?
                    {
                        return Ok(());
                    }
                    if row.contains_key("statements") {
                        let namespace = row.get_object_id("statements").map_err(|_| corrupt())?;
                        tx.retire_statements(&namespace.bytes())?;
                    }
                    tx.inner.delete(tx.table, &header)?;
                    tx.internal_write(|tx| tx.delete("config", "transactions", &row["_id"]))?;
                    Ok(())
                })?;
            }
        }
    }
}

impl DocumentTransaction<'_> {
    pub(crate) fn last_transaction(&mut self, id: &Id) -> Result<Option<(i64, bool)>> {
        self.inner
            .get(self.table, &key(id)?)?
            .map(|bytes| {
                let saved = decode_document(bytes)?;
                let n = saved.get_i64("txnNum").map_err(|_| corrupt())?;
                match saved.get("state") {
                    None => Ok((n, false)),
                    Some(Bson::String(s)) if s == "committed" => Ok((n, true)),
                    _ => Err(corrupt()),
                }
            })
            .transpose()
    }

    pub(crate) fn retry_reply(
        &mut self,
        attempt: Attempt<'_>,
        statement: i32,
        command: &str,
    ) -> Result<Option<Document>> {
        let Some(header) = self.inner.get(self.table, &key(attempt.id)?)? else {
            return Ok(None);
        };
        let header = decode_document(header)?;
        if header.get_i64("txnNum").map_err(|_| corrupt())? != attempt.number {
            return Ok(None);
        }
        let namespace = header.get_object_id("statements").map_err(|_| corrupt())?;
        let Some(bytes) = self
            .inner
            .get(self.table, &statement_key(namespace, statement))?
        else {
            return Ok(None);
        };
        let mut saved = decode_document(bytes)?;
        if saved.get_i64("txnNum").map_err(|_| corrupt())? != attempt.number {
            return Ok(None);
        }
        if saved.get_str("command").map_err(|_| corrupt())? != command {
            return Err(Error::new(
                217,
                "IncompleteTransactionHistory",
                "The statement has already executed with a different command",
            ));
        }
        match saved.remove("reply") {
            Some(Bson::Document(reply)) => Ok(Some(reply)),
            _ => Err(corrupt()),
        }
    }

    pub(crate) fn save_statement(
        &mut self,
        attempt: Attempt<'_>,
        statement: i32,
        command: &str,
        reply: &Document,
    ) -> Result<()> {
        self.save_transaction(attempt, Some((statement, command, reply)))
    }

    pub(crate) fn save_transaction(
        &mut self,
        attempt: Attempt<'_>,
        statement: Option<(i32, &str, &Document)>,
    ) -> Result<()> {
        let header = key(attempt.id)?;
        let last = self
            .inner
            .get(self.table, &header)?
            .map(decode_document)
            .transpose()?;
        self.journal
            .session(attempt, statement.map(|s| s.0), last.as_ref());
        let at = self.advance_replica_time()?;
        let id = Bson::Document(attempt.id.to_document());
        let mut row = doc! {"_id":id,"txnNum":attempt.number,
        "lastWriteOpTime":{"ts":at,"t":attempt.term},"lastWriteDate":bson::DateTime::now()};
        let mut namespace = None;
        let mut single = statement.map(|s| s.0);
        if let Some(prior) = last.as_ref().filter(|r| r.contains_key("statements")) {
            let slots = prior.get_object_id("statements").map_err(|_| corrupt())?;
            let number = prior.get_i64("txnNum").map_err(|_| corrupt())?;
            let only = match prior.get("onlyStatement") {
                Some(Bson::Int32(index)) => Some(*index),
                None => None,
                _ => return Err(corrupt()),
            };
            // The common single-statement retryable write overwrites
            // the same slot. Changing statement IDs must not leak slots
            // for an active session that never reaches its idle timeout.
            let overwrite = only.is_some() && only == single;
            if overwrite || (number == attempt.number && statement.is_some()) {
                namespace = Some(slots);
                if !overwrite {
                    single = None;
                }
            } else if let Some(index) = only {
                self.inner
                    .delete(self.table, &statement_key(slots, index))?;
            } else {
                self.retire_statements(&slots.bytes())?;
            }
        }
        if let Some((index, command, reply)) = statement {
            let saved = doc! {"txnNum":attempt.number,"command":command,"reply":reply.clone()};
            let namespace = *namespace.get_or_insert_with(ObjectId::new);
            self.inner.put(
                self.table,
                &statement_key(namespace, index),
                &crate::codec::encode(&saved)?,
            )?;
        } else {
            row.insert("state", "committed");
        }
        self.internal_write(|tx| tx.mirror_config("transactions", row.clone()))?;
        // Keep the source of truth outside the user-visible collection.
        // Direct catalog edits must never cause a stored write to be replayed.
        if let Some(namespace) = namespace {
            row.insert("statements", namespace);
            if let Some(index) = single {
                row.insert("onlyStatement", index);
            }
        }
        self.inner
            .put(self.table, &header, &crate::codec::encode(&row)?)?;
        Ok(())
    }

    fn mirror_config(&mut self, collection: &str, row: Document) -> Result<()> {
        if let Some(old) = self.get("config", collection, &row["_id"])? {
            self.find_modify_selected(
                "config",
                collection,
                Some(old),
                Some(crate::update::Applied {
                    log: crate::update::Log::Pipeline,
                    document: row,
                    modified: true,
                }),
                false,
                false,
            )?;
        } else {
            self.insert("config", collection, &row)?;
        }
        Ok(())
    }

    const DEFAULTS: &'static [u8] = b"\x10rwConcern";

    pub(crate) fn load_concern_defaults(&mut self) -> Result<Option<Document>> {
        self.inner
            .get(self.table, Self::DEFAULTS)?
            .map(decode_document)
            .transpose()
    }

    pub(crate) fn save_concern_defaults(&mut self, row: &Document) -> Result<()> {
        self.inner
            .put(self.table, Self::DEFAULTS, &crate::codec::encode(row)?)?;
        self.internal_write(|tx| tx.mirror_config("settings", row.clone()))
    }
}
