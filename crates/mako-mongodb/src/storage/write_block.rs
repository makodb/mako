//! Serialize a single voter's durable barrier with application commits.
use super::*;
use crate::replica::{valid_block_reason, Node};

const KEY: &[u8] = b"\x10userWriteBlock";

impl DocumentTransaction<'_> {
    pub(crate) fn user_write_block(&mut self) -> Result<Option<String>> {
        let Some(bytes) = self.inner.get(self.table, KEY)? else {
            return Ok(None);
        };
        std::str::from_utf8(&bytes)
            .ok()
            .filter(|s| valid_block_reason(s))
            .map(|s| Some(s.to_owned()))
            .ok_or_else(|| Error::new(1, "InternalError", "invalid persisted user write block"))
    }
}

impl Store {
    pub(crate) fn set_user_write_block(
        &self,
        worker: &mut Worker,
        node: &Node,
        cmd: &Document,
    ) -> Result<Document> {
        if !node.single_voter() {
            return Err(Error::unsupported(
                "user write blocking requires a single voter",
            ));
        }
        let enabled = cmd
            .get_bool("global")
            .map_err(|_| Error::bad_value("missing global switch"))?;
        let reason = cmd.get_str("reason").unwrap_or("Unspecified");
        self.database.check_worker(worker)?;
        if worker.1.is_some() {
            return Err(Error::new(
                263,
                "OperationNotSupportedInTransaction",
                "cannot stage a user write block",
            ));
        }
        let mut gate = self.lock_gate()?;
        self.transaction_under_gate(worker, &mut gate, |tx| {
            node.check_writable_term()?;
            let previous = tx.user_write_block()?;
            if enabled {
                if let Some(previous) = previous {
                    if previous != reason {
                        return Err(Error::new(
                            20,
                            "IllegalOperation",
                            format!(
                                "Writes already blocked for {previous}, cannot enable for {reason}"
                            ),
                        ));
                    }
                    return Ok(());
                }
                tx.inner.put(tx.table, KEY, reason.as_bytes())?;
            } else if previous.is_some() {
                tx.inner.delete(tx.table, KEY)?;
            } else {
                return Ok(());
            }
            // This private key has no user oplog entry, but its commit
            // advances the replica's applied time like a catalog change.
            tx.inner.logical_write = true;
            Ok(())
        })?;
        // Make the new state visible only after successful commit, before
        // another request can acquire the same storage gate.
        node.user_writes_blocked
            .store(enabled, AtomicOrdering::Release);
        drop(gate);
        Ok(doc! {"ok":1.0})
    }
}
