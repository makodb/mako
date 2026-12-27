//! A setDefaultRWConcern command uses the previous write policy for its own
//! acknowledgment. The new document becomes visible after native commit,
//! including when the old acknowledgment could not be satisfied.
use super::*;

const READ: &str = "defaultReadConcern";
const WRITE: &str = "defaultWriteConcern";
const ID: &str = "ReadWriteConcernDefaults";

pub(super) struct Defaults {
    row: Document,
    refreshed: DateTime,
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            row: doc! {"_id":ID},
            refreshed: DateTime::now(),
        }
    }
}

impl Defaults {
    fn describe(&self, initialized: bool, memory: bool) -> Document {
        let mut result = self.row.clone();
        result.remove("_id");
        if result.contains_key(READ) {
            result.insert("defaultReadConcernSource", "global");
        } else {
            result.insert(READ, doc! {"level":"local"});
            result.insert("defaultReadConcernSource", "implicit");
        }
        if result.contains_key(WRITE) {
            result.insert("defaultWriteConcernSource", "global");
        } else {
            if initialized {
                result.insert(WRITE, doc! {"w":"majority","wtimeout":0});
            }
            result.insert("defaultWriteConcernSource", "implicit");
        }
        if memory {
            result.insert("inMemory", true);
        }
        result.insert("localUpdateWallClockTime", self.refreshed);
        result.insert("ok", 1.0);
        result
    }

    pub(super) fn write(&self, cmd: &Document) -> Result<Document> {
        let supplied = cmd.get_document("writeConcern").ok();
        if let Some(explicit) = supplied.filter(|wc| wc.contains_key("w")) {
            return crate::write_concern::effective(explicit);
        }
        let mut merged = match self.row.get_document(WRITE) {
            Ok(custom) => {
                let mut options = custom.clone();
                options.insert("provenance", "customDefault");
                options
            }
            Err(_) => doc! {"w":"majority","provenance":"implicitDefault"},
        };
        if let Some(options) = supplied {
            if options.contains_key("j") || options.contains_key("fsync") {
                merged.remove("wtimeout");
                if options.contains_key("j")
                    || options
                        .get("fsync")
                        .map(crate::operation_command::truthy)
                        .transpose()?
                        .unwrap_or(false)
                {
                    merged.remove("j");
                    merged.remove("fsync");
                }
            }
            for (key, value) in options {
                if key == "wtimeout" && crate::key::numeric_i64(value)?.unwrap_or(0) == 0 {
                    continue;
                }
                merged.insert(key.clone(), value.clone());
            }
        }
        crate::write_concern::effective(&merged)
    }

    fn proposal(&self, cmd: &Document, primary: &Member) -> Result<Document> {
        let read = cmd.get_document(READ).ok();
        let write = cmd.get_document(WRITE).ok();
        if read.is_none() && write.is_none() {
            return Err(Error::bad_value(
                r#"At least one of the "defaultReadConcern" or "defaultWriteConcern" fields must be present"#,
            ));
        }
        let mut row = self.row.clone();
        if let Some(rc) = read {
            let level = rc.get_str("level").ok();
            if let Some(name @ ("snapshot" | "linearizable")) = level {
                return Err(Error::bad_value(format!(
                    "level: '{name}' is not suitable for the default read concern"
                )));
            }
            for field in ["afterOpTime", "afterClusterTime", "atClusterTime"] {
                if rc.contains_key(field) {
                    return Err(Error::bad_value(format!(
                        "'{field}' is not suitable for the default read concern"
                    )));
                }
            }
            if let Some(name) = level {
                if rc.get_str("provenance").is_ok() {
                    return Err(Error::bad_value(
                        "'provenance' must be unset in default read concern",
                    ));
                }
                row.insert(READ, doc! {"level":name});
            } else {
                row.remove(READ);
            }
        }
        if let Some(wc) = write {
            if wc.is_empty() {
                if row.contains_key(WRITE) {
                    return Err(Error::new(
                        20,
                        "IllegalOperation",
                        "The global default write concern cannot be unset once it is set.",
                    ));
                }
            } else {
                if !wc.contains_key("w") {
                    return Err(Error::bad_value(
                        "Default write concern must have 'w' field.",
                    ));
                }
                if wc.get_str("provenance").is_ok() {
                    return Err(Error::bad_value(
                        "'provenance' must be unset in default write concern",
                    ));
                }
                let mut normalized = crate::write_concern::effective(wc)?;
                match &normalized["w"] {
                    Bson::Int32(0)=>return Err(Error::bad_value("Unacknowledged write concern is not suitable for the default write concern")),
                    Bson::String(mode) if mode!="majority"=>{primary.pattern(mode)?;}
                    _=>(),
                }
                normalized.remove("provenance");
                row.insert(WRITE, normalized);
            }
        }
        Ok(row)
    }
}

impl Node {
    pub(super) fn defaults(&self) -> MutexGuard<'_, Defaults> {
        self.defaults.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn restore_defaults(
        &self,
        tx: &mut crate::storage::DocumentTransaction<'_>,
    ) -> Result<()> {
        if let Some(row) = tx.load_concern_defaults()? {
            self.defaults().row = row;
        }
        Ok(())
    }

    pub(super) fn get_defaults(&self, cmd: &Document) -> Document {
        self.defaults()
            .describe(self.initialized(), cmd.get_bool("inMemory") == Ok(true))
    }

    pub(super) fn set_defaults(
        &self,
        store: &Store,
        worker: &mut Worker,
        cmd: &Document,
    ) -> Result<Document> {
        let primary = self
            .lock()?
            .member
            .clone()
            .ok_or_else(|| Error::new(10107, "NotWritablePrimary", "not primary"))?;
        let mut defaults = self.defaults();
        let concern = defaults.write(cmd)?;
        let mut row = defaults.proposal(cmd, &primary)?;
        store.transaction(worker, |tx| {
            row.insert("updateOpTime", tx.advance_replica_time()?);
            row.insert("updateWallClockTime", DateTime::now());
            tx.save_concern_defaults(&row)
        })?;
        defaults.row = row;
        defaults.refreshed = DateTime::now();
        let result = defaults.describe(true, false);
        drop(defaults);
        if let Err(error) = self.confirm_write(store, &primary, &concern) {
            let info = super::concern::concern_error(&error, concern);
            let mut detail = error.response();
            detail.remove("ok");
            detail.insert("errInfo", info.clone());
            let mut message = error.message;
            message.extend_from_slice(b"; Error details: ");
            crate::bson_diagnostic::document(&mut message, &info)?;
            return Err(Error::from_bytes(error.code, error.name, message)
                .with_details(doc! {"writeConcernError":detail}));
        }
        Ok(result)
    }

    pub(super) fn transaction_read(
        &self,
        cmd: &Document,
        name: &str,
    ) -> Result<(String, &'static str)> {
        let explicit = cmd
            .get_document("readConcern")
            .ok()
            .filter(|rc| !rc.is_empty());
        if let Some(rc) = explicit {
            return Ok((
                rc.get_str("level").unwrap_or("local").into(),
                "clientSupplied",
            ));
        }
        if !matches!(name, "create" | "createIndexes") {
            if let Ok(rc) = self.defaults().row.get_document(READ) {
                let level = rc.get_str("level").map_err(|_| invalid_state())?;
                if level == "available" {
                    return Err(Error::new(72,"InvalidOptions","The readConcern level must be either 'local' (default), 'majority' or 'snapshot' in order to run in a transaction"));
                }
                return Ok((level.to_owned(), "customDefault"));
            }
        }
        Ok(("local".into(), "implicitDefault"))
    }
}
