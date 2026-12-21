//! Bind the owner of every statement before the first effect. Admission
//! keeps this placement stable until the entire command has returned.
use super::*;

pub(crate) struct Batch<'a> {
    pub targets: Vec<bool>,
    local_address: String,
    peer: &'a Peer,
    session: Option<Session>,
}

impl<'a> Batch<'a> {
    pub(crate) fn plan(
        store: &'a Store,
        worker: &mut Worker,
        name: &str,
        cmd: &Document,
        items: &[Bson],
    ) -> Result<Option<Self>> {
        if !active() || items.len() < 2 {
            return Ok(None);
        }
        let (Ok(db), Ok(coll)) = (cmd.get_str("$db"), cmd.get_str(name)) else {
            return Ok(None);
        };
        let Some(map) = store.read_transaction(worker, |tx| tx.distributed(db, coll))? else {
            return Ok(None);
        };
        let targets = ranges::destinations(&map, name, items)?;
        if targets.iter().all(|v| !*v) {
            return Ok(None);
        }
        if items.len() > 256
            || [
                "autocommit",
                "startTransaction",
                "txnNumber",
                "stmtId",
                "stmtIds",
            ]
            .iter()
            .any(|key| cmd.contains_key(*key))
        {
            return Err(Error::unsupported(
                "Paired batches require at most 256 non-transactional statements",
            ));
        }
        let node = store.replica.get().ok_or_else(unavailable)?;
        let peer = node
            .shard_peer
            .as_ref()
            .filter(|p| !p.config && p.address == map.address)
            .ok_or_else(unavailable)?;
        Ok(Some(Self {
            targets,
            peer,
            local_address: node.config_address()?.0,
            session: None,
        }))
    }

    pub(crate) fn send(
        &mut self,
        body: &Document,
        field: &str,
        items: &[Bson],
    ) -> Result<Document> {
        if self.session.is_none() {
            self.session = Some(self.peer.connect(&self.local_address)?);
        }
        let session = self.session.as_mut().ok_or_else(invalid)?;
        session.send(&codec::encode(body)?, Some((field, items)))
    }
}
