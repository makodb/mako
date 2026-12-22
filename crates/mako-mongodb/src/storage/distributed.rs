//! Durable two-member transaction records. The coordinator changes its
//! decision in the transaction that publishes its own writes. The data
//! member stores a private delta, including oplog entries, until it learns
//! the decision. No network request can supply a delta or a storage key.
use super::*;
use crate::{codec, replica::participant::Attempt, session::Id};
use bson::{spec::BinarySubtype, Binary};

#[cfg(test)]
mod tests;

const COORDINATOR: &[u8] = b"\x10coordinator-v1";
const PREPARED: &[u8] = b"\x10prepared-v1";
const FINISHED: &[u8] = b"\x10finished-v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ticket {
    nonce: ObjectId,
    pub(crate) id: Id,
    pub(crate) number: i64,
    pub(crate) config: String,
    pub(crate) data: String,
}

pub(crate) fn busy() -> Error {
    Error::new(
        117,
        "ConflictingOperationInProgress",
        "A prepared transaction awaits resolution",
    )
}

fn invalid() -> Error {
    Error::new(1, "InternalError", "Invalid distributed transaction record")
}

impl Ticket {
    pub(crate) fn new(attempt: Attempt<'_>, config: String, data: String) -> Self {
        Self {
            nonce: ObjectId::new(),
            id: attempt.id.clone(),
            number: attempt.number,
            config,
            data,
        }
    }

    pub(crate) fn document(&self) -> Document {
        doc! {"nonce":self.nonce, "session":self.id.to_document(), "number":self.number,
        "config":&self.config, "data":&self.data}
    }

    pub(crate) fn parse(row: &Document) -> Result<Self> {
        let ticket = Self {
            nonce: row.get_object_id("nonce").map_err(|_| invalid())?,
            id: Id::parse_at(row.get("session").ok_or_else(invalid)?, "session")?,
            number: row.get_i64("number").map_err(|_| invalid())?,
            config: row.get_str("config").map_err(|_| invalid())?.to_owned(),
            data: row.get_str("data").map_err(|_| invalid())?.to_owned(),
        };
        if ticket.number < 0 || ticket.document() != *row {
            return Err(invalid());
        }
        Ok(ticket)
    }

    fn read(row: &Document) -> Result<Self> {
        Self::parse(row.get_document("ticket").map_err(|_| invalid())?)
    }
}

fn binary(bytes: &[u8]) -> Binary {
    Binary {
        subtype: BinarySubtype::Generic,
        bytes: bytes.to_vec(),
    }
}

fn bytes(value: &Bson) -> Result<&[u8]> {
    match value {
        Bson::Binary(Binary {
            subtype: BinarySubtype::Generic,
            bytes,
        }) => Ok(bytes),
        _ => Err(invalid()),
    }
}

impl batch::Pending {
    /// Only ordinary operations on existing collections can participate.
    /// Never discard any side effect required to complete a prepared write.
    pub(crate) fn check_distributed(&self) -> Result<()> {
        if !self.changed()
            || !self.unclaimed.is_empty()
            || !self.cache_invalidations.is_empty()
            || self
                .view
                .writes
                .keys()
                .any(|key| key.is_empty() || key[0] >= 16)
            || !self.database_changes.is_empty()
            || !self.capped_changes.is_empty()
            || !self.index_changes.is_empty()
            || !self.buckets.is_empty()
            || self
                .entries
                .iter()
                .any(|e| !matches!(e.get_str("op"), Ok("i" | "u" | "d")))
        {
            return Err(Error::unsupported(
                "Distributed writes require ordinary existing collections",
            ));
        }
        Ok(())
    }

    fn private_delta(&self, ticket: &Ticket) -> Result<Vec<u8>> {
        self.check_distributed()?;
        if self.number != Some(ticket.number) {
            return Err(invalid());
        }
        let writes = self
            .view
            .writes
            .iter()
            .map(|(key, value)| {
                doc! {"k":binary(key), "v":value.as_deref().map(binary)}
            })
            .collect::<Vec<_>>();
        let images = self
            .images
            .iter()
            .map(|(i, row)| doc! {"i":*i as i64, "v":row.clone()})
            .collect::<Vec<_>>();
        let row = doc! {"ticket":ticket.document(),"writes":writes,"entries":self.entries.clone(),"images":images};
        let encoded = codec::encode(&row)?;
        if encoded.len() > MAX_BSON_BYTES {
            return Err(Error::unsupported(
                "Prepared changes exceed the private record limit",
            ));
        }
        Ok(encoded)
    }
}

impl Store {
    pub(crate) fn sync_decision(&self) -> Result<()> {
        self.database.flush(false)?;
        Ok(())
    }

    pub(crate) fn prepare_participant(
        &self,
        worker: &mut Worker,
        ticket: &Ticket,
        pending: &batch::Pending,
    ) -> Result<()> {
        self.database.check_worker(worker)?;
        let bytes = pending.private_delta(ticket)?;
        {
            let mut gate = self.lock_gate()?;
            self.check_batch(worker, pending)?;
            self.transaction_under_gate(worker, &mut gate, |tx| {
                if tx.prepared_transaction()?.is_some() {
                    return Err(busy());
                }
                tx.inner.put(tx.table, PREPARED, &bytes)?;
                Ok(())
            })?;
        }
        self.sync_decision()
    }
}

impl DocumentTransaction<'_> {
    fn private_row(&mut self, key: &[u8]) -> Result<Option<Document>> {
        self.inner
            .get(self.table, key)?
            .map(decode_document)
            .transpose()
    }

    pub(crate) fn prepared_transaction(&mut self) -> Result<Option<Ticket>> {
        self.private_row(PREPARED)?
            .as_ref()
            .map(Ticket::read)
            .transpose()
    }

    pub(crate) fn coordinator(&mut self) -> Result<Option<(Ticket, bool)>> {
        self.private_row(COORDINATOR)?
            .map(|row| {
                Ok((
                    Ticket::read(&row)?,
                    row.get_bool("committed").map_err(|_| invalid())?,
                ))
            })
            .transpose()
    }

    pub(crate) fn begin_decision(&mut self, ticket: &Ticket) -> Result<()> {
        if self.coordinator()?.is_some() {
            return Err(busy());
        }
        self.save_decision(ticket, false)
    }

    pub(crate) fn commit_decision(&mut self, ticket: &Ticket) -> Result<()> {
        if self.coordinator()? != Some((ticket.clone(), false)) {
            return Err(busy());
        }
        self.save_decision(ticket, true)
    }

    fn save_decision(&mut self, ticket: &Ticket, committed: bool) -> Result<()> {
        let row = doc! {"ticket":ticket.document(), "committed":committed};
        self.inner
            .put(self.table, COORDINATOR, &codec::encode(&row)?)?;
        Ok(())
    }

    pub(crate) fn forget_decision(&mut self, ticket: &Ticket, committed: bool) -> Result<()> {
        if self.coordinator()? != Some((ticket.clone(), committed)) {
            return Err(busy());
        }
        self.inner.delete(self.table, COORDINATOR)?;
        Ok(())
    }

    /// The caller verified the outcome with the configured coordinator.
    /// Data, session history, receipt and removal of the prepare are atomic.
    pub(crate) fn finish_participant(
        &mut self,
        ticket: &Ticket,
        commit: bool,
        term: i64,
    ) -> Result<()> {
        if let Some(saved) = self.private_row(FINISHED)? {
            if Ticket::read(&saved)? == *ticket {
                return if saved.get_bool("committed") == Ok(commit) {
                    Ok(())
                } else {
                    Err(invalid())
                };
            }
        }
        if let Some(prepared) = self.private_row(PREPARED)? {
            if Ticket::read(&prepared)? != *ticket {
                return Err(busy());
            }
            if commit {
                self.publish_delta(&prepared)?;
                self.save_transaction(
                    Attempt {
                        id: &ticket.id,
                        number: ticket.number,
                        term,
                    },
                    None,
                )?;
            }
            self.inner.delete(self.table, PREPARED)?;
        } else if commit {
            return Err(invalid());
        }
        // An abort can precede a prepare if the request never arrived.
        let saved = doc! {"ticket":ticket.document(), "committed":commit};
        self.inner
            .put(self.table, FINISHED, &codec::encode(&saved)?)?;
        Ok(())
    }

    fn publish_delta(&mut self, prepared: &Document) -> Result<()> {
        for write in prepared.get_array("writes").map_err(|_| invalid())? {
            let write = write.as_document().ok_or_else(invalid)?;
            let key = bytes(write.get("k").ok_or_else(invalid)?)?;
            if key.is_empty() || key[0] >= 16 {
                return Err(invalid());
            }
            let value = match write.get("v").ok_or_else(invalid)? {
                Bson::Null => None,
                v => Some(bytes(v)?),
            };
            self.publish_batch_key(key, value)?;
        }
        for entry in prepared.get_array("entries").map_err(|_| invalid())? {
            self.journal
                .entries
                .push(entry.as_document().ok_or_else(invalid)?.clone());
        }
        for image in prepared.get_array("images").map_err(|_| invalid())? {
            let image = image.as_document().ok_or_else(invalid)?;
            let i = usize::try_from(image.get_i64("i").map_err(|_| invalid())?)
                .map_err(|_| invalid())?;
            self.journal
                .images
                .push((i, image.get_document("v").map_err(|_| invalid())?.clone()));
        }
        Ok(())
    }
}
