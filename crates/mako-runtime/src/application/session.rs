//! The metadata key, number index and gateway receipt are removed by one
//! journal decision, both in the native batch and in this in-memory image.
use super::*;

pub(super) fn lost_race(e: &Error) -> bool {
    matches!(
        e.code,
        ErrorCode::OldNumber
            | ErrorCode::SessionExpired
            | ErrorCode::SessionBusy
            | ErrorCode::Conflict
    )
}

impl Index {
    pub fn session_command(
        &self,
        position: Position,
        fingerprint: [u8; 32],
        host_index: u64,
        command: &sessions::Command,
        stamp: sessions::Stamp,
    ) -> Result<Change> {
        let mut change = self.next(position, fingerprint)?;
        if !change.duplicate {
            match self.sessions.command(
                &self.transactions,
                command,
                stamp,
                host_index,
                position.index,
            ) {
                Ok(delta) => change.session = delta,
                Err(e) if lost_race(&e) => (),
                Err(e) => return Err(e),
            }
        }
        Ok(change)
    }

    pub(super) fn publish_session(
        &mut self,
        delta: sessions::Change,
        registration: Option<&Entry>,
    ) {
        for id in &delta.remove {
            self.transactions.remove(id);
            if delta.remove_receipts {
                self.receipts.remove(&(id.incarnation, id.attempt));
            }
        }
        self.sessions.publish(delta, registration);
    }

    pub(super) fn validate_receipt(&self, receipt: &GatewayReceipt) -> Result<()> {
        let request = &receipt.request;
        if !self.sessions.managed(request.client) {
            return Ok(());
        }
        let saved = self
            .sessions
            .registered(request.client, request.sequence)
            .and_then(|id| self.transactions.get(&id))
            .and_then(|entry| entry.participant.as_ref())
            .filter(|p| p.outcome == Some(journal::Outcome::Commit));
        if saved.and_then(|p| p.receipt.as_ref()) != Some(receipt) {
            return Err(invalid("gateway receipt has no committed transaction"));
        }
        Ok(())
    }
}

fn delete(mut key: Vec<u8>) -> (Vec<u8>, Vec<u8>) {
    key.insert(0, 0xff);
    (key, Vec::new())
}

impl Change {
    pub fn removes_participant(&self, running: &sessions::Running) -> bool {
        self.session
            .remove
            .iter()
            .any(|id| running.holds_rows(id.incarnation, id.attempt))
    }

    pub(super) fn session_metadata(&self, metadata: &mut mako_storage_api::Metadata) -> Result<()> {
        if let Some((id, live)) = &self.session.update {
            let key = metadata_key(4, id)?;
            metadata.push(match live {
                Some(live) => (key, crate::wire::encode(live)?),
                None => delete(key),
            });
            for tx in &self.session.remove {
                // The next run of a gateway request can have the same key.
                if self.entry.as_ref().map(|entry| entry.transaction.id) != Some(*tx) {
                    metadata.push(delete(metadata_key(2, tx)?));
                }
                if self.session.remove_receipts {
                    metadata.push(delete(metadata_key(3, &(tx.incarnation, tx.attempt))?));
                }
            }
            if let Some((key, reply)) = &self.session.reply {
                metadata.push((metadata_key(5, key)?, crate::wire::encode(reply)?));
            }
            for key in &self.session.remove_replies {
                metadata.push(delete(metadata_key(5, key)?));
            }
        }
        Ok(())
    }
}
