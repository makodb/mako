//! Durable single-owner collection replacement. The physical record and
//! index trees can be reused when the owner stays local. Invalidate old
//! cursors, usage counters and plans with a new catalog generation and UUID.
use super::*;
use crate::router::{
    collection::{bound, format_key},
    replacement::{Admission, OPERATIONS},
};
use bson::DateTime;

pub(crate) fn idle(row: &Document) -> Result<()> {
    if row.contains_key("reshardingFields") {
        return Err(Error::new(
            117,
            "ConflictingOperationInProgress",
            "collection placement is already changing",
        ));
    }
    Ok(())
}

fn identity(row: &Document, field: &str) -> Result<Uuid> {
    Ok(Uuid::from_bytes(crate::session::uuid(
        field,
        row.get(field).ok_or_else(invalid)?,
    )?))
}

impl DocumentTransaction<'_> {
    fn advance_placement(&mut self, row: &Document, by: u32) -> Result<()> {
        let mut chunks = self.routing_chunks(row)?;
        let i = self.advance_ddl_version(&mut chunks, by)?;
        self.update_routing_row("chunks", &chunks[i])
    }
    pub(super) fn rejected_replacement(&mut self, row: &Document, err: Error) -> Result<Admission> {
        self.advance_placement(row, 2)?;
        Ok(Admission::Done(err.response()))
    }

    pub(crate) fn repeat_replacement(
        &mut self,
        row: &Document,
        provenance: &str,
        arguments: &Document,
    ) -> Result<Option<Admission>> {
        let Ok(fields) = row.get_document("reshardingFields") else {
            return Ok(None);
        };
        let uuid = fields.get("uuid").ok_or_else(invalid)?;
        let record = self.get("config", OPERATIONS, uuid)?.ok_or_else(invalid)?;
        if record.get_str("provenance") != Ok(provenance)
            || record.get_document("arguments").ok() != Some(arguments)
        {
            return Err(Error::new(117,"ConflictingOperationInProgress","Another reshard collection with different arguments is already running for the same namespace"));
        }
        Ok(Some(Admission::Pending(record)))
    }

    pub(crate) fn begin_unshard(
        &mut self,
        row: Document,
        arguments: Document,
        millis: i64,
    ) -> Result<Admission> {
        idle(&row)?;
        let to = arguments.get_str("toShard").ok();
        let ns = row.get_str("_id").map_err(|_| invalid())?;
        let key = doc! {"_id":1};
        for range in self.zones(ns)? {
            for (field, edge) in [("min", Bson::MinKey), ("max", Bson::MaxKey)] {
                let point = range.get_document(field).map_err(|_| invalid())?;
                if !point.keys().eq(key.keys()) {
                    return self.rejected_replacement(&row,Error::new(16634,"Location16634",format!(
                        "field names of bound {} do not match those of keyPattern {{ _id: 1 }}",format_key(point)?)));
                }
                if point.get("_id") != Some(&edge) {
                    return self.rejected_replacement(&row,Error::new(72,"InvalidOptions",
                        "Specified zones and shardDistribution are conflicting with the existing shard/zone, shard configdoesn't belong to zone "));
                }
            }
        }
        if to.is_some_and(|name| name != "config") {
            return self.rejected_replacement(&row,Error::new(20,"IllegalOperation","Cannot migrate data in a cluster before a second shard has been successfully added"));
        }
        self.admit_replacement(row, "unshardCollection", key, arguments, millis)
    }

    pub(super) fn admit_replacement(
        &mut self,
        mut row: Document,
        provenance: &str,
        key: Document,
        arguments: Document,
        millis: i64,
    ) -> Result<Admission> {
        let original = identity(&row, "uuid")?;
        let ns = row.get_str("_id").map_err(|_| invalid())?;
        let (db, _) = ns.split_once('.').ok_or_else(invalid)?;
        let start = DateTime::now();
        let ready = DateTime::from_millis(start.timestamp_millis().saturating_add(millis));
        let uuid = Uuid::new();
        let job = doc! {"_id":uuid,"ns":ns,"sourceUUID":original,"reshardingKey":&key,"provenance":provenance,
        "arguments":arguments,"state":"applying","startTime":start,"readyAt":ready};
        let fields = doc! {"uuid":uuid,"state":"applying","startTime":start,"provenance":provenance,
        "donorFields":{"tempNs":format!("{db}.system.resharding.{original}"),"reshardingKey":key,"recipientShardIds":["config"]}};
        row.insert("reshardingFields", fields);
        self.advance_placement(&row, 3)?;
        self.update_routing_row("collections", &row)?;
        self.internal_write(|tx| {
            tx.insert("config", OPERATIONS, &job)?;
            Ok(())
        })?;
        Ok(Admission::Pending(job))
    }

    fn replacement_source(&mut self, job: &Document) -> Result<Document> {
        let ns = job.get_str("ns").map_err(|_| invalid())?;
        let (db, coll) = ns.split_once('.').ok_or_else(invalid)?;
        let row = self.routing_entry(db, coll)?.ok_or_else(invalid)?;
        let owner = row
            .get_document("reshardingFields")
            .map_err(|_| invalid())?;
        if row.get("uuid") != job.get("sourceUUID") || owner.get("uuid") != job.get("_id") {
            return Err(invalid());
        }
        Ok(row)
    }

    fn retire_replacement(&mut self, job: &Document) -> Result<()> {
        self.internal_write(|tx| {
            if !tx.delete("config", OPERATIONS, job.get("_id").ok_or_else(invalid)?)? {
                return Err(invalid());
            }
            Ok(())
        })
    }

    pub(crate) fn abort_replacement(&mut self, job: &Document) -> Result<()> {
        let mut row = self.replacement_source(job)?;
        row.remove("reshardingFields");
        self.advance_placement(&row, 2)?;
        self.update_routing_row("collections", &row)?;
        self.retire_replacement(job)
    }

    pub(crate) fn finish_replacement(&mut self, job: &Document) -> Result<Document> {
        let mut row = self.replacement_source(job)?;
        let ns = job.get_str("ns").map_err(|_| invalid())?;
        let (db, coll) = ns.split_once('.').ok_or_else(invalid)?;
        let key = job.get_document("reshardingKey").map_err(|_| invalid())?;
        let points = [bound(key, Bson::MinKey), bound(key, Bson::MaxKey)];
        let mut meta = self.metadata(db, coll, false)?.ok_or_else(invalid)?;
        if meta.uuid != identity(job, "sourceUUID")? {
            return Err(invalid());
        }
        if meta.indexes.iter().any(|i| i.build.is_some()) {
            return Err(Error::new(
                12587,
                "BackgroundOperationInProgressForNamespace",
                format!("index build in progress for {ns}"),
            ));
        }
        self.forget_indexes(db, &meta);
        meta.generation = ObjectId::new().bytes();
        meta.uuid = identity(job, "_id")?;
        self.register_indexes(db, &meta);
        self.inner
            .put(self.table, &catalog_key(db, coll)?, &meta.encode()?)?;
        self.cache_invalidations
            .push(crate::plan_cache::Invalidation::Drop(
                db.into(),
                coll.into(),
            ));
        self.remove_placement(&row, true)?;
        row.remove("reshardingFields");
        row.insert("lastmodEpoch", ObjectId::new());
        row.insert("lastmod", DateTime::now());
        row.insert("timestamp", self.clock.timestamp()?);
        row.insert("uuid", meta.uuid);
        row.insert("key", key);
        row.insert("unique", false);
        row.insert("unsplittable", true);
        self.install_placement(&row, &points, 4)?;
        self.retire_replacement(job)?;
        Ok(doc! {"ok":1.0})
    }
}
