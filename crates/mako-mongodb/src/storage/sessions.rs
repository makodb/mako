//! Session records use ordinary durable BSON rows and TTL indexes.
use super::*;
use crate::session::Id;

impl Store {
    pub(crate) fn ensure_sessions_index(&self, worker: &mut Worker, timeout: i32) -> Result<()> {
        let seconds = timeout
            .checked_mul(60)
            .ok_or_else(|| Error::bad_value("session timeout is too large"))?;
        let present = self.transaction(worker, |tx| {
            let Some(mut metadata) = tx.metadata("config", "system.sessions", false)? else {
                return Ok(false);
            };
            let Some(index) = metadata.indexes.iter_mut().find(|index| {
                index.build.is_none() && index.spec.get_str("name") == Ok("lsidTTLIndex")
            }) else {
                return Ok(false);
            };
            if index.spec.get_i32("expireAfterSeconds") != Ok(seconds) {
                let mut changed = index.spec.clone();
                changed.insert("expireAfterSeconds", seconds);
                index.spec = crate::index_spec::normalize(&changed)?;
                tx.inner.put(
                    tx.table,
                    &catalog_key("config", "system.sessions")?,
                    &metadata.encode()?,
                )?;
            }
            Ok(true)
        })?;
        if !present {
            let spec = crate::index_spec::normalize(
                &doc! {"key": {"lastUse":1}, "name":"lsidTTLIndex", "expireAfterSeconds":seconds},
            )?;
            self.create_indexes(worker, "config", "system.sessions", &[spec])?;
        }
        Ok(())
    }
}

impl DocumentTransaction<'_> {
    pub(crate) fn refresh_session(&mut self, id: &Id, now: bson::DateTime) -> Result<()> {
        let identifier = Bson::Document(id.to_document());
        let metadata = self.metadata("config", "system.sessions", true)?.unwrap();
        let (key, previous) = self.locate(&metadata.id, &encode_id(&identifier)?)?;
        if let Some(previous) = previous {
            let old = decode_document(previous)?;
            let mut new = old.clone();
            new.insert("lastUse", now);
            let bytes = crate::codec::encode(&new)?;
            if bytes.len() > MAX_BSON_BYTES {
                return Err(Error::new(
                    10334,
                    "BSONObjectTooLarge",
                    "session record exceeds maximum BSON size",
                ));
            }
            self.remove_secondary_indexes(&metadata, &old, &key)?;
            self.inner.put(self.table, &key, &bytes)?;
            self.insert_secondary_indexes("config", "system.sessions", &metadata, &new, &key)?;
        } else {
            self.insert(
                "config",
                "system.sessions",
                &doc! {"_id": identifier, "lastUse": now},
            )?;
        }
        Ok(())
    }
}
