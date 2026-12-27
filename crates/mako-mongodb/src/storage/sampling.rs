//! Sample settings and sampled queries have private key ranges. A drop or
//! rename removes the setting in the same commit as the catalog change.
//! Sorting sample keys by expiry permits bounded background deletion.
use super::*;
use crate::query_sampling::{Sample, Sampler};
use bson::{DateTime, Uuid};

const CONFIG: &[u8] = b"\x10sampler\0";
const SAMPLES: &[u8] = b"\x10samples\0";
const PAGE: usize = 32;

fn config_key(db: &str, name: &str) -> Vec<u8> {
    [CONFIG, db.as_bytes(), b".", name.as_bytes()].concat()
}

fn sample_key(at: i64, id: Uuid) -> Vec<u8> {
    [SAMPLES, &at.to_be_bytes(), &id.bytes()].concat()
}

fn corrupt() -> Error {
    Error::new(1, "InternalError", "invalid query sampler metadata")
}

fn config(rate: Option<f64>) -> Document {
    match rate {
        Some(rate) => doc! {"mode":"full", "samplesPerSecond":rate},
        None => doc! {"mode":"off"},
    }
}

impl Store {
    pub(crate) fn configure_sampler(
        &self,
        worker: &mut Worker,
        namespace: &str,
        rate: Option<f64>,
    ) -> Result<Document> {
        let node = self
            .replica
            .get()
            .ok_or_else(|| Error::unsupported("sampling requires replication"))?;
        if !(node.single_voter() || self.config_server() && crate::router::active()) {
            return Err(Error::unsupported(
                "sampling requires a single voting member or the embedded router",
            ));
        }
        let (db, name) = namespace
            .split_once('.')
            .ok_or_else(|| Error::bad_value("expected a collection namespace"))?;
        crate::collection_stats::validate_namespace(db, name)?;
        if matches!(db, "admin" | "local" | "config") || name.starts_with("system.") {
            return Err(Error::unsupported(
                "sampling requires an ordinary collection",
            ));
        }
        let key = config_key(db, name);
        if key.len() > MAX_KEY_BYTES {
            return Err(Error::bad_value("namespace too long for query sampling"));
        }
        let mut gate = self.lock_gate()?;
        let (uuid, old) = self.transaction_under_gate(worker, &mut gate, |tx| {
            node.check_writable_term()?;
            let meta = tx.lookup_collection(db, name)?.ok_or_else(|| {
                Error::new(
                    26,
                    "NamespaceNotFound",
                    format!("collection {namespace} not found"),
                )
            })?;
            if meta.options.contains_key("encryptedFields")
                || meta.options.contains_key("timeseries")
            {
                return Err(Error::unsupported("cannot sample this collection type"));
            }
            let old = tx
                .inner
                .get(tx.table, &key)?
                .map(decode_document)
                .transpose()?
                .filter(|d| d.get("uuid") == Some(&Bson::from(meta.uuid)))
                .map(|row| row.get_f64("rate").map_err(|_| corrupt()))
                .transpose()?;
            tx.advance_replica_time()?;
            if let Some(rate) = rate {
                let value = crate::codec::encode(&doc! {"uuid":meta.uuid,"rate":rate})?;
                tx.inner.put(tx.table, &key, &value)?;
            } else if old.is_some() {
                tx.inner.delete(tx.table, &key)?;
            }
            Ok((meta.uuid, old))
        })?;
        // Publish before releasing the gate so a concurrent DDL commit cannot
        // be followed by a late activation for the old generation.
        node.sampler.configure(namespace, uuid, rate);
        let mut reply = doc! {"ok":1.0, "newConfiguration":config(rate)};
        if let Some(old) = old {
            reply.insert("oldConfiguration", config(Some(old)));
        }
        Ok(reply)
    }

    pub(crate) fn write_samples(
        &self,
        worker: &mut Worker,
        entries: &[Arc<Sample>],
        purge: bool,
    ) -> Result<Option<bool>> {
        let mut gate = self.lock_catalog()?;
        if !self.diagnostic_write_allowed()?
            || !self
                .replica
                .get()
                .is_some_and(|node| node.writable_primary())
        {
            return Ok(None);
        }
        self.transaction_under_gate(worker, &mut gate, |tx| {
            for row in entries {
                let key = sample_key(row.expires, row.id);
                tx.inner.put(tx.table, &key, &row.bytes)?;
            }
            if purge {
                let until = DateTime::now().timestamp_millis().saturating_add(1);
                let end = [SAMPLES, &until.to_be_bytes()].concat();
                let rows = tx.inner.scan(tx.table, SAMPLES, Some(&end), PAGE)?;
                let more = rows.len() == PAGE;
                for (key, _) in rows {
                    tx.inner.delete(tx.table, &key)?;
                }
                return Ok(Some(more));
            }
            Ok(Some(false))
        })
    }
}

impl DocumentTransaction<'_> {
    pub(super) fn remove_sampling(&mut self, db: &str, name: &str) -> Result<()> {
        let key = config_key(db, name);
        if key.len() <= MAX_KEY_BYTES && self.inner.get(self.table, &key)?.is_some() {
            self.inner.delete(self.table, &key)?;
        }
        Ok(())
    }

    pub(super) fn remove_sampling_database(&mut self, db: &str) -> Result<()> {
        let mut start = config_key(db, "");
        let end = prefix_successor(&start);
        loop {
            let rows = self.inner.scan(self.table, &start, Some(&end), PAGE)?;
            let Some((last, _)) = rows.last() else {
                return Ok(());
            };
            start = exclusive_after(last);
            for (key, _) in rows {
                self.inner.delete(self.table, &key)?;
            }
        }
    }

    pub(crate) fn restore_sampling(&mut self, sampler: &Sampler) -> Result<()> {
        let mut start = CONFIG.to_vec();
        let end = prefix_successor(CONFIG);
        loop {
            let rows = self.inner.scan(self.table, &start, Some(&end), PAGE)?;
            let Some((last, _)) = rows.last() else {
                return Ok(());
            };
            start = exclusive_after(last);
            for (key, value) in rows {
                let ns = std::str::from_utf8(&key[CONFIG.len()..]).map_err(|_| corrupt())?;
                let (db, name) = ns.split_once('.').ok_or_else(corrupt)?;
                let row = decode_document(value)?;
                let rate = row.get_f64("rate").map_err(|_| corrupt())?;
                if !(rate > 0.0 && rate <= 50.0) {
                    return Err(corrupt());
                }
                if let Some(meta) = self.catalog_entry(db, name)? {
                    if row.get("uuid") == Some(&Bson::from(meta.uuid)) {
                        sampler.configure(ns, meta.uuid, Some(rate));
                    }
                }
            }
        }
    }

    pub(crate) fn sampled_queries(&mut self, namespace: Option<&str>) -> Result<Snapshot> {
        let mut writer = SnapshotWriter::new()?;
        let mut start = SAMPLES.to_vec();
        let end = prefix_successor(SAMPLES);
        loop {
            crate::session_cache::check_interrupt()?;
            let rows = self.inner.scan(self.table, &start, Some(&end), PAGE)?;
            let Some((last, _)) = rows.last() else {
                return writer.finish();
            };
            start = exclusive_after(last);
            for (_, value) in rows {
                let row = decode_document(value)?;
                if namespace.is_none_or(|name| row.get_str("ns") == Ok(name)) {
                    writer.push(&row)?;
                }
            }
        }
    }
}
