//! Persist the session watermark and statement results in the same native
//! write as the user data. Reuse each statement slot across transaction
//! numbers. Only a matching number can recover the saved response.
use super::*;
use crate::{replica::participant::Attempt, session::Id};

fn key(id: &Id, statement: Option<i32>) -> Result<Vec<u8>> {
    let mut key = vec![17];
    key.extend(crate::codec::encode(&id.to_document())?);
    if let Some(index) = statement {
        key.extend(index.to_be_bytes());
    }
    Ok(key)
}

fn corrupt() -> Error {
    Error::new(1, "InternalError", "invalid transaction history")
}

impl DocumentTransaction<'_> {
    pub(crate) fn last_transaction(&mut self, id: &Id) -> Result<Option<(i64, bool)>> {
        self.inner
            .get(self.table, &key(id, None)?)?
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
        let Some(bytes) = self
            .inner
            .get(self.table, &key(attempt.id, Some(statement))?)?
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
        let saved = doc! {"txnNum":attempt.number,"command":command,"reply":reply.clone()};
        self.inner.put(
            self.table,
            &key(attempt.id, Some(statement))?,
            &crate::codec::encode(&saved)?,
        )?;
        self.save_transaction(attempt, Some(statement))
    }

    pub(crate) fn save_transaction(
        &mut self,
        attempt: Attempt<'_>,
        statement: Option<i32>,
    ) -> Result<()> {
        let last = self
            .inner
            .get(self.table, &key(attempt.id, None)?)?
            .map(decode_document)
            .transpose()?;
        self.journal.session(attempt, statement, last.as_ref());
        let at = self.advance_replica_time()?;
        let id = Bson::Document(attempt.id.to_document());
        let mut row = doc! {"_id":id,"txnNum":attempt.number,
        "lastWriteOpTime":{"ts":at,"t":attempt.term},"lastWriteDate":bson::DateTime::now()};
        if statement.is_none() {
            row.insert("state", "committed");
        }
        // Keep the source of truth outside the user-visible collection.
        // Direct catalog edits must never cause a stored write to be replayed.
        self.inner.put(
            self.table,
            &key(attempt.id, None)?,
            &crate::codec::encode(&row)?,
        )?;
        self.internal_write(|tx| tx.mirror_config("transactions", row))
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
