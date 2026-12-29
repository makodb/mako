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
                let mut information = index.information();
                information.insert("expireAfterSeconds", seconds);
                index.spec = crate::index_spec::normalize(&changed)?;
                index.information = Some(information);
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
    pub(crate) fn refresh_session(
        &mut self,
        id: &Id,
        now: bson::DateTime,
        user: Option<&str>,
    ) -> Result<()> {
        let identifier = Bson::Document(id.to_document());
        let metadata = self.metadata("config", "system.sessions", true)?.unwrap();
        if let Some((key, previous)) = self.lookup_record(&metadata, &identifier)? {
            let old = decode_document(previous)?;
            // A member refresh may have committed while the local periodic
            // pass waited for the write gate. Never move lastUse backwards.
            if old.get_datetime("lastUse").is_ok_and(|last| *last >= now) {
                return Ok(());
            }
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
            self.index_record(
                "config",
                "system.sessions",
                &metadata,
                &new,
                &key,
                Some(&old),
            )?;
            self.touch_collection(&metadata.id)?;
        } else {
            let mut entry = doc! {"_id":identifier,"lastUse":now};
            if let Some(user) = user {
                entry.insert("user", user);
            }
            self.insert("config", "system.sessions", &entry)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_ttl_repair_preserves_catalog_information_and_survives_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let index_id = {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            let spec = crate::index_spec::normalize(&doc! {
                "key": {"lastUse": 1}, "name": "lsidTTLIndex", "expireAfterSeconds": 5,
                "hidden": true, "prepareUnique": true
            })
            .unwrap();
            store
                .create_indexes(&mut worker, "config", "system.sessions", &[spec])
                .unwrap();
            let index_id = store
                .read_transaction(&mut worker, |tx| {
                    Ok(tx
                        .metadata("config", "system.sessions", false)?
                        .unwrap()
                        .indexes[0]
                        .id)
                })
                .unwrap();
            for timeout in [30, 30, 2, 0, 30] {
                store.ensure_sessions_index(&mut worker, timeout).unwrap();
                store
                    .read_transaction(&mut worker, |tx| {
                        let metadata = tx.metadata("config", "system.sessions", false)?.unwrap();
                        let index = &metadata.indexes[0];
                        assert_eq!(index.id, index_id);
                        assert_eq!(index.spec.get_i32("expireAfterSeconds"), Ok(timeout * 60));
                        let information = index.information();
                        assert_eq!(information.get_i32("expireAfterSeconds"), Ok(timeout * 60));
                        assert_eq!(information.get_bool("hidden"), Ok(true));
                        assert_eq!(information.get_bool("prepareUnique"), Ok(true));
                        assert_eq!(crate::index_spec::normalize(&information)?, index.spec);
                        Ok(())
                    })
                    .unwrap();
            }
            index_id
        };
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store.ensure_sessions_index(&mut worker, 30).unwrap();
        store
            .read_transaction(&mut worker, |tx| {
                let metadata = tx.metadata("config", "system.sessions", false)?.unwrap();
                assert_eq!(metadata.indexes[0].id, index_id);
                assert_eq!(
                    metadata.indexes[0]
                        .information()
                        .get_i32("expireAfterSeconds"),
                    Ok(1800)
                );
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn session_refresh_invalidates_only_its_collection_guard_and_rolls_back() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let id = Id::parse_at(
            &Bson::Document(doc! {"id": bson::Uuid::from_bytes([1; 16])}),
            "lsid",
        )
        .unwrap();
        let now = bson::DateTime::from_millis;
        store
            .transaction(&mut worker, |tx| {
                tx.refresh_session(&id, now(1), None)?;
                tx.insert("target", "rows", &doc! {"_id":1})?;
                Ok(())
            })
            .unwrap();
        let (session, other) = store
            .read_transaction(&mut worker, |tx| {
                Ok((
                    tx.write_guard("config", "system.sessions", None, None)?,
                    tx.write_guard("target", "rows", None, None)?,
                ))
            })
            .unwrap();
        let aborted: Result<()> = store.transaction(&mut worker, |tx| {
            tx.refresh_session(&id, now(2), None)?;
            Err(Error::bad_value("abort session refresh"))
        });
        assert!(aborted.is_err());
        store
            .transaction(&mut worker, |tx| {
                assert!(tx.matches_write_guard("config", "system.sessions", &session)?);
                tx.refresh_session(&id, now(3), None)
            })
            .unwrap();
        store
            .read_transaction(&mut worker, |tx| {
                assert!(!tx.matches_write_guard("config", "system.sessions", &session)?);
                assert!(tx.matches_write_guard("target", "rows", &other)?);
                Ok(())
            })
            .unwrap();
    }
}
