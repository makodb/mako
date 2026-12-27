//! Buffer logical writes beside the pending native keys. The commit gate
//! orders their timestamps. The capped log and user records are applied by
//! the same storage decision, including transactions that span connections.
use super::*;
use crate::replica::{participant::Attempt, OPLOG};
use bson::{DateTime, Timestamp};

mod diff;
mod images;
mod scan;

impl Store {
    pub(crate) fn oplog_disk_space(&self) -> u64 {
        self.database
            .filesystem_usage()
            .map_or(0, |usage| usage.total.saturating_sub(usage.used))
    }
}

// An appendOplogNote payload is chosen by a client. Never trust a message
// that says "initiating set" as evidence that the log has not rolled over.
const FIRST_RECORD: &[u8] = b"\x10oplog-start";

#[derive(Default)]
pub(super) struct Journal {
    term: i64,
    protect: bool,
    pub(super) entries: Vec<Document>,
    pub(super) images: Vec<(usize, Document)>,
    session: Option<Box<Session>>,
    earlier: Vec<Timestamp>,
}

struct Session {
    id: Document,
    number: i64,
    statement: Option<i32>,
    previous: Document,
}

impl Journal {
    pub(super) fn new(term: Option<i64>) -> Self {
        Self {
            protect: term.is_some(),
            term: term.unwrap_or(0),
            ..Self::default()
        }
    }

    pub(super) fn requires_primary(&self) -> bool {
        self.session.is_some() || !self.entries.is_empty()
    }

    pub(super) fn enabled(&self, db: &str, name: &str) -> bool {
        self.term > 0
            && db != "local"
            && name != crate::profiler::COLLECTION
            && !(db == "config"
                && matches!(
                    name,
                    "transactions" | "system.sessions" | "image_collection" | "system.preimages"
                ))
    }

    pub(super) fn created(&mut self, db: &str, name: &str, meta: &Collection) {
        if !self.enabled(db, name) {
            return;
        }
        let mut options = doc! {"create":name};
        options.extend(meta.options.clone());
        if !meta.clustered() && !meta.options.contains_key("timeseries") {
            options.insert("idIndex", meta.identifier_spec());
        }
        let op = doc! {"op":"c","ns":format!("{db}.$cmd"),"ui":meta.uuid,"o":options};
        // Creation with options first initializes the empty catalog entry.
        if let Some(last) = self.entries.last_mut().filter(|e| {
            e.get("ui") == op.get("ui")
                && e.get_document("o")
                    .is_ok_and(|o| o.get_str("create") == Ok(name))
        }) {
            *last = op;
        } else {
            self.entries.push(op);
        }
    }

    pub(super) fn command(&mut self, db: &str, meta: &Collection, body: Document) {
        if self.term > 0 && db != "local" {
            self.entries
                .push(doc! {"op":"c","ns":format!("{db}.$cmd"),"ui":meta.uuid,"o":body});
        }
    }

    pub(super) fn command_with_previous(
        &mut self,
        db: &str,
        meta: &Collection,
        body: Document,
        previous: Document,
    ) {
        if self.term > 0 && db != "local" {
            self.entries.push(
                doc! {"op":"c","ns":format!("{db}.$cmd"),"ui":meta.uuid,"o":body,"o2":previous},
            );
        }
    }

    pub(super) fn drop_database(&mut self, db: &str) {
        if self.term > 0 && db != "local" {
            self.entries
                .push(doc! {"op":"c","ns":format!("{db}.$cmd"),"o":{"dropDatabase":1},"fromMigrate":false});
        }
    }

    pub(super) fn insert(&mut self, db: &str, name: &str, meta: &Collection, row: &Document) {
        if self.enabled(db, name) {
            self.entries
                .push(doc! {"op":"i","ns":format!("{db}.{name}"),"ui":meta.uuid,
                "o":row,"o2":{"_id":row["_id"].clone()}});
        }
    }

    pub(super) fn delete(&mut self, db: &str, name: &str, meta: &Collection, row: &Document) {
        if self.enabled(db, name) {
            self.capture(meta, row);
            self.entries
                .push(doc! {"op":"d","ns":format!("{db}.{name}"),"ui":meta.uuid,
                "o":{"_id":row["_id"].clone()}});
        }
    }

    pub(super) fn update(
        &mut self,
        db: &str,
        name: &str,
        meta: &Collection,
        old: &Document,
        new: &crate::update::Applied,
    ) -> Result<()> {
        if self.enabled(db, name) {
            let change = diff::operation(old, &new.document, &new.log)?;
            self.capture(meta, old);
            self.entries
                .push(doc! {"op":"u","ns":format!("{db}.{name}"),"ui":meta.uuid,
                "o":change,"o2":{"_id":old["_id"].clone()}});
        }
        Ok(())
    }

    pub(super) fn session(
        &mut self,
        attempt: Attempt<'_>,
        statement: Option<i32>,
        last: Option<&Document>,
    ) {
        if self.term == 0 {
            return;
        }
        let previous = last
            .filter(|record| record.get_i64("txnNum") == Ok(attempt.number))
            .and_then(|record| record.get_document("lastWriteOpTime").ok())
            .cloned()
            .unwrap_or_else(|| doc! {"ts":Timestamp{time:0,increment:0},"t":-1_i64});
        self.session = Some(Box::new(Session {
            id: attempt.id.to_document(),
            number: attempt.number,
            statement,
            previous,
        }));
    }

    pub(super) fn reserve(&mut self, clock: &crate::update_value::Clock) -> Result<()> {
        // An implicit collection creation precedes its first write. An
        // explicit transaction instead keeps both in the same applyOps.
        if self.entries.len() > 1 && self.session.as_ref().is_none_or(|s| s.statement.is_some()) {
            let commands = self
                .entries
                .iter()
                .take(self.entries.len() - 1)
                .take_while(|op| op.get_str("op") == Ok("c"))
                .count();
            for _ in 0..commands {
                self.earlier.push(clock.timestamp()?);
            }
        }
        Ok(())
    }
}

fn decorate(entry: &mut Document, ts: Timestamp, term: i64, wall: DateTime) {
    entry.extend(doc! {"ts":ts,"t":term,"v":2_i64,"wall":wall});
}

pub(super) fn address(at: Timestamp) -> [u8; 12] {
    let mut key = [0; 12];
    key[4..8].copy_from_slice(&at.time.to_be_bytes());
    key[8..].copy_from_slice(&at.increment.to_be_bytes());
    key
}

impl DocumentTransaction<'_> {
    // Guard the physical destination too. Indirect operations such as a
    // rename, applyOps or $out may name it outside the command's first field.
    pub(super) fn writable(&self, db: &str, collection: &str) -> Result<()> {
        if self.journal.protect || matches!(self.placement, Placement::MemberLocal) {
            crate::replica::writable(db, collection)?;
            if crate::router::active() && db == "local" {
                return Err(crate::router::local_error());
            }
            if matches!(self.placement, Placement::ConfigServer)
                && crate::router::protected(db, collection)
            {
                return Err(Error::new(
                    20,
                    "IllegalOperation",
                    "cannot modify the routing catalog directly",
                ));
            }
            if (db == "local") != matches!(self.placement, Placement::MemberLocal)
                && matches!(
                    self.placement,
                    Placement::Replicated(_) | Placement::MemberLocal
                )
            {
                return Err(Error::new(
                    20,
                    "IllegalOperation",
                    "cannot move a write between replicated and member-local storage",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn writable_namespace(&mut self, db: &str, collection: &str) -> Result<()> {
        self.writable(db, collection)?;
        if self.journal.protect && db == "config" && collection == "settings" {
            if let Some(row) = self.get(
                db,
                collection,
                &Bson::String("ReadWriteConcernDefaults".into()),
            )? {
                self.writable_record(db, collection, &row)?;
            }
        }
        Ok(())
    }

    pub(super) fn writable_record(&self, db: &str, collection: &str, row: &Document) -> Result<()> {
        self.writable(db, collection)?;
        if self.journal.protect
            && db == "config"
            && collection == "settings"
            && row.get_str("_id") == Ok("ReadWriteConcernDefaults")
        {
            return Err(Error::new(
                20,
                "IllegalOperation",
                "Use setDefaultRWConcern to change read and write concern defaults",
            ));
        }
        Ok(())
    }

    pub(crate) fn internal_write<T>(
        &mut self,
        write: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let protect = std::mem::replace(&mut self.journal.protect, false);
        let result = write(self);
        self.journal.protect = protect;
        result
    }

    pub(crate) fn resize_oplog(&mut self, size: Option<i64>, hours: Option<f64>) -> Result<()> {
        let mut meta = self
            .metadata("local", OPLOG, false)?
            .filter(|m| m.idless(OPLOG))
            .ok_or_else(|| Error::new(26, "NamespaceNotFound", "oplog does not exist"))?;
        if let Some(bytes) = size {
            meta.options.insert("size", crate::capped::number(bytes));
            self.inner
                .put(self.table, &catalog_key("local", OPLOG)?, &meta.encode()?)?;
            self.touch_collection(&meta.id)?;
        }
        self.oplog.hours = hours;
        Ok(())
    }

    pub(crate) fn start_oplog(
        &mut self,
        at: Timestamp,
        term: i64,
        initial: bool,
        state: &crate::replica::oplog::State,
    ) -> Result<()> {
        self.oplog.retain_for_hours = state.hours();
        if let Some(meta) = self.metadata("local", OPLOG, false)? {
            if !meta.idless(OPLOG) || !meta.indexes.is_empty() {
                return Err(Error::new(
                    20,
                    "IllegalOperation",
                    "local.oplog.rs is not a compatible capped operation log",
                ));
            }
        } else {
            let options = crate::collection_validation_options::Options {
                capped: crate::capped::Options {
                    enabled: Some(true),
                    size: Some(state.initial_bytes),
                    auto_index: Some(false),
                    ..Default::default()
                },
                ..Default::default()
            };
            self.create_validated_collection(
                "local",
                OPLOG,
                &options,
                &crate::expression::Context::default(),
            )?;
        }
        let mut entry =
            doc! {"op":"n","ns":"","o":{"msg":if initial {"initiating set"}else{"new primary"}}};
        decorate(&mut entry, at, term, DateTime::now());
        if initial {
            self.inner.put(self.table, FIRST_RECORD, &address(at))?;
        }
        self.append_log(&entry, at)
    }

    pub(crate) fn oplog_note(&mut self, data: &Document) {
        self.journal.entries.push(doc! {"op":"n","ns":"","o":data});
    }

    pub(super) fn log_drop(&mut self, db: &str, name: &str, meta: &Collection) -> Result<()> {
        let body = doc! {"drop":name};
        if meta.capped() {
            let count = self.capped_usage(&meta.id)?.count;
            self.journal.command_with_previous(
                db,
                meta,
                body,
                doc! {"numRecords":crate::capped::number(count as i64)},
            );
        } else {
            self.journal.command(db, meta, body);
        }
        Ok(())
    }

    // Keep a count beside the log for collections created by this member.
    // Updating at publication avoids adding a shared key to the participant
    // write set. A drop need not walk an entire large collection.
    fn update_log_counts(&mut self, entries: &mut [Document]) -> Result<()> {
        let key = |uuid: &bson::Binary| {
            let mut key = b"\x10records".to_vec();
            key.extend_from_slice(&uuid.bytes);
            key
        };
        // A multi-insert or delete touches a counter once per namespace
        // even if thousands of operations share a storage decision.
        let mut pending = std::collections::BTreeMap::<Vec<u8>, i64>::new();
        for event in entries {
            let Some(Bson::Binary(uuid)) = event.get("ui") else {
                continue;
            };
            match event.get_str("op") {
                Ok("i") => *pending.entry(key(uuid)).or_default() += 1,
                Ok("d") => *pending.entry(key(uuid)).or_default() -= 1,
                Ok("c") => {
                    let body = event.get_document("o").expect("command entry");
                    if body.contains_key("create") {
                        self.inner
                            .put(self.table, &key(uuid), &0_i64.to_be_bytes())?;
                    }
                    if let Some(Bson::Binary(replaced)) = body.get("dropTarget") {
                        let id = key(replaced);
                        pending.remove(&id);
                        self.inner.delete(self.table, &id)?;
                    }
                    if body.contains_key("drop") {
                        let id = key(uuid);
                        let delta = pending.remove(&id).unwrap_or(0);
                        if !event.contains_key("o2") {
                            if let Some(count) = self.log_count(&id)? {
                                event.insert("o2",doc!{"numRecords":crate::capped::number(count.saturating_add(delta))});
                            }
                        }
                        self.inner.delete(self.table, &id)?;
                    }
                }
                _ => (),
            }
        }
        for (id, delta) in pending {
            if delta == 0 {
                continue;
            }
            if let Some(count) = self.log_count(&id)? {
                self.inner
                    .put(self.table, &id, &count.saturating_add(delta).to_be_bytes())?;
            }
        }
        Ok(())
    }

    fn log_count(&mut self, id: &[u8]) -> Result<Option<i64>> {
        self.inner
            .get(self.table, id)?
            .map(|bytes| {
                bytes.try_into().map(i64::from_be_bytes).map_err(|_| {
                    Error::new(1, "InternalError", "invalid operation log record count")
                })
            })
            .transpose()
    }

    fn append_log(&mut self, entry: &Document, at: Timestamp) -> Result<()> {
        let meta = self
            .metadata("local", OPLOG, false)?
            .ok_or_else(|| Error::new(26, "NamespaceNotFound", "local.oplog.rs is missing"))?;
        let sequence = address(at);
        let key = document_key(&meta.id, &sequence);
        let bytes = crate::codec::encode(entry)?;
        self.inner.insert(self.table, &key, &bytes)?;
        self.inner
            .put(self.table, &record_generation_key(&key)?, &sequence)?;
        self.inner.put(
            self.table,
            &record_address::counter_key(&meta.id),
            &sequence,
        )?;
        self.write_capped(&meta, entry, None)?;
        self.touch_collection(&meta.id)
    }

    pub(super) fn publish_log(&mut self, at: Timestamp) -> Result<()> {
        let mut journal = std::mem::take(&mut self.journal);
        if journal.entries.is_empty() {
            return Ok(());
        }
        self.update_log_counts(&mut journal.entries)?;
        let wall = DateTime::now();
        self.store_images(&mut journal, at, wall)?;
        for (earlier, mut command) in journal
            .earlier
            .iter()
            .zip(journal.entries.drain(..journal.earlier.len()))
        {
            decorate(&mut command, *earlier, journal.term, wall);
            self.append_log(&command, *earlier)?;
        }
        let txn = journal
            .session
            .as_ref()
            .is_some_and(|s| s.statement.is_none());
        let mut entry = if txn || journal.entries.len() > 1 {
            doc! {"op":"c","ns":"admin.$cmd","o":{"applyOps":journal.entries}}
        } else {
            journal.entries.pop().expect("one operation")
        };
        if let Some(s) = journal.session {
            entry.insert("lsid", s.id);
            entry.insert("txnNumber", s.number);
            entry.insert("prevOpTime", s.previous);
            if let Some(stmt) = s.statement {
                entry.insert("stmtId", stmt);
            }
        }
        decorate(&mut entry, at, journal.term, wall);
        self.append_log(&entry, at)
    }
}
