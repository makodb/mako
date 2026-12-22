//! Routing catalog entries are tied to the physical collection UUID.
//! The index, collection row and first chunk commit together.
use super::*;
use crate::router::collection::{bucket_key, format_key, hashed, shard_index, ShardCollection};
use bson::DateTime;

fn incompatible(message: impl Into<String>) -> Error {
    Error::new(72, "InvalidOptions", message)
}

pub(super) fn prefix(index: &Document, key: &Document, check_direction: bool) -> Result<bool> {
    if index.len() < key.len() {
        return Ok(false);
    }
    for ((field, value), (expected, kind)) in index.iter().zip(key) {
        if field != expected || (check_direction && !crate::compare::compare(value, kind)?.is_eq())
        {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn preserves_uniqueness(spec: &Document, key: &Document) -> Result<bool> {
    if spec.get_bool("unique") != Ok(true) && spec.get_bool("prepareUnique") != Ok(true) {
        return Ok(true);
    }
    let pattern = spec.get_document("key").map_err(|_| invalid())?;
    if pattern.keys().next().and_then(|f| f.as_str()) == Some("_id") {
        return Ok(true);
    }
    prefix(pattern, key, false)
}

pub(super) fn id_key(key: &Document) -> bool {
    key.len() == 1 && key.contains_key("_id") && !hashed(key)
}

pub(super) fn cross_database_rename((db, name): (&str, &str)) -> Error {
    Error::new(125, "CommandFailed", format!("Source and destination collections must be on the same database because {db}.{name} is sharded."))
}

impl DocumentTransaction<'_> {
    // A bounded scan is also used when changing several rows of the same
    // catalog. Save the keys before mutating a secondary index.
    pub(crate) fn routing_rows(
        &mut self,
        table: &str,
        select: impl Fn(&Document) -> bool,
    ) -> Result<Vec<Document>> {
        let mut after = None;
        let mut rows = Vec::new();
        loop {
            crate::session_cache::check_interrupt()?;
            let batch = self.scan("config", table, after.as_deref(), 64)?;
            let done = batch.len() < 64;
            after = batch.last().map(|(k, _)| k.clone());
            rows.extend(batch.into_iter().map(|(_, d)| d).filter(&select));
            if done {
                return Ok(rows);
            }
        }
    }

    pub(crate) fn routing_entry(&mut self, db: &str, coll: &str) -> Result<Option<Document>> {
        if !matches!(self.placement, Placement::ConfigServer)
            || matches!(db, "local" | "config" | "admin")
        {
            return Ok(None);
        }
        self.get(
            "config",
            "collections",
            &Bson::String(format!("{db}.{coll}")),
        )
    }

    /// An unsharded collection can retain a placement and a single _id
    /// chunk. Only genuinely sharded collections restrict user indexes,
    /// validate shard-key writes or use sharded result envelopes.
    pub(crate) fn sharded_entry(&mut self, db: &str, coll: &str) -> Result<Option<Document>> {
        Ok(self
            .routing_entry(db, coll)?
            .filter(|r| r.get_bool("unsplittable") != Ok(true)))
    }

    pub(crate) fn update_routing_row(&mut self, table: &str, row: &Document) -> Result<()> {
        let id = row.get("_id").ok_or_else(invalid)?;
        self.internal_write(|tx| {
            tx.delete("config", table, id)?;
            tx.insert("config", table, row)?;
            Ok(())
        })
    }

    pub(super) fn compatible_index(
        &mut self,
        index: &crate::catalog::Index,
        key: &Document,
    ) -> Result<bool> {
        self.shard_key_index(index, key, false)
    }

    pub(super) fn shard_key_index(
        &mut self,
        index: &crate::catalog::Index,
        key: &Document,
        allow_multikey: bool,
    ) -> Result<bool> {
        let spec = &index.spec;
        if index.build.is_some()
            || spec.get_bool("hidden") == Ok(true)
            || spec.get_bool("sparse") == Ok(true)
            || spec.contains_key("partialFilterExpression")
            || spec.contains_key("collation")
        {
            return Ok(false);
        }
        if !prefix(spec.get_document("key").map_err(|_| invalid())?, key, true)? {
            return Ok(false);
        }
        let mut tree = Tree::secondary(&mut self.inner, self.table, index.id, spec, false)?;
        Ok(tree.root()?.is_some_and(|r| r.ready)
            && (allow_multikey
                || tree
                    .multikey_paths()?
                    .is_some_and(|paths| paths.iter().all(BTreeSet::is_empty))))
    }

    fn ensure_shard_index(
        &mut self,
        db: &str,
        coll: &str,
        meta: &Collection,
        request: &ShardCollection<'_>,
        key: &Document,
        series: Option<&crate::timeseries::Series>,
    ) -> Result<()> {
        let mut supported = id_key(key);
        for index in &meta.indexes {
            let spec = &index.spec;
            if !preserves_uniqueness(spec, key)? {
                return Err(incompatible(format!("can't shard collection '{}' with unique index on {}, proposed shard key {}. Uniqueness can't be maintained unless the shard key is a prefix", request.ns,format_key(spec.get_document("key").map_err(|_|invalid())?)?,format_key(key)?)));
            }
            if !self.compatible_index(index, key)? {
                continue;
            }
            if request.unique && request.enforce {
                if spec.get_document("key").map_err(|_| invalid())?.len() != key.len() {
                    continue;
                }
                if spec.get_bool("unique") != Ok(true) {
                    return Err(incompatible(format!("can't shard collection {}, {} index not unique, and unique index explicitly specified",request.ns,format_key(key)?)));
                }
            }
            supported = true;
        }
        if supported {
            return Ok(());
        }
        if !request.create {
            return Err(Error::new(
                6373200,
                "Location6373200",
                "Must have an index compatible with the proposed shard key",
            ));
        }
        let (start, end) = scan_range(&meta.id, None)?;
        if !self
            .inner
            .scan(self.table, &start, Some(&end), 1)?
            .is_empty()
        {
            return Err(incompatible("Please create an index that starts with the proposed shard key before sharding the collection. "));
        }
        self.create_empty_indexes(
            db,
            coll,
            &[shard_index(request.key, request.unique, series)?],
        )?;
        let updated = self.metadata(db, coll, false)?.ok_or_else(invalid)?;
        for index in &updated.indexes {
            if self.compatible_index(index, key)? {
                return Ok(());
            }
        }
        Err(incompatible("couldn't find valid index for shard key"))
    }

    pub(crate) fn shard_collection(&mut self, request: &ShardCollection<'_>) -> Result<()> {
        let ns = request.ns;
        let (db, coll) = ns.split_once('.').ok_or_else(invalid)?;
        if crate::timeseries::is_bucket(coll) {
            return Err(Error::new(
                5731501,
                "Location5731501",
                "Sharding a buckets collection is not allowed",
            ));
        }
        if matches!(db, "admin" | "config") || coll.starts_with("system.") {
            return Err(Error::new(
                20,
                "IllegalOperation",
                format!("Special collection '{ns}' can't be registered in the sharding catalog"),
            ));
        }
        let current = self.logical_bucket(db, coll)?;
        self.assign_database(db, None)?;
        let series = if let Some(bucket) = current.as_ref() {
            if let Some(spec) = &request.series {
                if spec.options() != bucket.series.options() {
                    return Err(incompatible(format!("The `timeseries` options provided must match the ones of the existing collection. Requested {} but found {}",format_key(&spec.options())?,format_key(&bucket.series.options())?)));
                }
            }
            Some(&bucket.series)
        } else {
            request.series.as_ref()
        };
        let physical;
        let physical_key;
        let (coll, key) = if let Some(series) = series {
            physical_key = bucket_key(request.key, series)?;
            if current.is_none() {
                series.validate_names(db, coll)?;
                let mut options = crate::collection_validation_options::Options::default();
                crate::timeseries::create::configure_bucket(series, &mut options);
                let context = crate::expression::Context::with_cluster_time(self.clock.current())
                    .with_database(db);
                self.create_timeseries(db, coll, series, &options, &context)?;
            }
            physical = format!("{}{coll}", crate::timeseries::PREFIX);
            (physical.as_str(), &physical_key)
        } else {
            (coll, request.key)
        };
        let previous = self.routing_entry(db, coll)?;
        if let Some(existing) = &previous {
            replacement::idle(existing)?;
        }
        if let Some(existing) = previous
            .as_ref()
            .filter(|r| r.get_bool("unsplittable") != Ok(true))
        {
            let previous = existing.get_document("key").map_err(|_| invalid())?;
            if previous.len() != key.len() || !prefix(previous, key, true)? {
                return Err(Error::new(23,"AlreadyInitialized",format!("Collection '{ns}' already exists with a differnt shard key. Requested {} but found {}",format_key(request.key)?,format_key(previous)?)));
            }
            let unique = existing.get_bool("unique").map_err(|_| invalid())?;
            if unique != request.unique {
                return Err(Error::new(23,"AlreadyInitialized",format!("Collection '{ns}' already exists with a different 'unique' option. Requested '{}' but found '{unique}'",request.unique)));
            }
            return Ok(());
        }
        let meta = self.metadata(db, coll, true)?.ok_or_else(invalid)?;
        if meta.capped() {
            return Err(incompatible("can't shard a capped collection"));
        }
        if meta.collation().is_some() && !request.simple {
            return Err(Error::bad_value("If no collation was specified, the collection collation must be {locale: 'simple'}"));
        }
        let points = self.initial_bounds(&format!("{db}.{coll}"), key, &meta, request.presplit)?;
        self.ensure_shard_index(db, coll, &meta, request, key, series)?;
        let at = self.clock.timestamp()?;
        let mut row = doc! {"_id":format!("{db}.{coll}"),"lastmodEpoch":ObjectId::new(),"lastmod":DateTime::now(),"timestamp":at,
        "uuid":meta.uuid,"key":key,"unique":request.unique,"noBalance":false};
        if let Some(series) = series {
            row.insert("timeseriesFields", series.options());
        }
        if let Some(collation) = meta.collation() {
            row.insert("defaultCollation", collation);
        }
        if let Some(old) = previous {
            self.remove_placement(&old, false)?;
        }
        self.install_placement(&row, &points, 0)?;
        // An existing placement returned above. Publish exactly one marker
        // with the initial routing decision, in the same journal transaction.
        if series.is_none() && self.journal.enabled(db, coll) {
            let description = doc! {
                "shardKey":key, "unique":request.unique, "presplitHashedZones":request.presplit
            };
            self.journal.entries.push(doc! {
                "op":"n", "ns":ns, "ui":meta.uuid, "o":{"msg":"shardCollection"},
                "o2":{"shardCollection":ns,"operationDescription":description}
            });
        }
        Ok(())
    }

    pub(super) fn install_placement(
        &mut self,
        row: &Document,
        points: &[Document],
        final_increment: u32,
    ) -> Result<()> {
        self.install_owner(row, points, final_increment, "config")
    }

    pub(super) fn install_owner(
        &mut self,
        row: &Document,
        points: &[Document],
        final_increment: u32,
        owner: &str,
    ) -> Result<()> {
        let at = row.get_timestamp("timestamp").map_err(|_| invalid())?;
        let uuid = row.get("uuid").ok_or_else(invalid)?;
        self.record_owner(
            row.get_str("_id").map_err(|_| invalid())?,
            Some(uuid),
            at,
            Some(owner),
        )?;
        self.internal_write(|tx| {
            tx.insert("config", "collections", row)?;
            for (i, pair) in points.windows(2).enumerate() {
                let mut increment = u32::try_from(i).map_err(|_| invalid())?;
                if i + 2 == points.len() {
                    increment = increment.checked_add(final_increment).ok_or_else(invalid)?;
                }
                let chunk = doc! {"_id":ObjectId::new(),"uuid":uuid,"min":&pair[0],"max":&pair[1],
                "shard":owner,"lastmod":Timestamp{time:1,increment},"onCurrentShardSince":at,
                "history":[{"validAfter":at,"shard":owner}]};
                tx.insert("config", "chunks", &chunk)?;
            }
            Ok(())
        })
    }

    pub(crate) fn routing_chunks(&mut self, row: &Document) -> Result<Vec<Document>> {
        let id = row.get("uuid").ok_or_else(invalid)?;
        let chunks = self.routing_rows("chunks", |d| d.get("uuid") == Some(id))?;
        if chunks
            .iter()
            .any(|chunk| chunk.get_timestamp("lastmod").is_err())
        {
            return Err(invalid());
        }
        sorted_ranges(chunks)
    }

    pub(in crate::storage) fn drop_routing_collection(
        &mut self,
        db: &str,
        coll: &str,
    ) -> Result<()> {
        let Some(row) = self.routing_entry(db, coll)? else {
            return Ok(());
        };
        replacement::idle(&row)?;
        if self.foreign_collection(&row)?.is_some() || self.distributed(db, coll)?.is_some() {
            return Err(Error::unsupported(
                "Cannot retire a remote placement locally",
            ));
        }
        self.record_removal(&row)?;
        self.remove_placement(&row, true)
    }

    pub(super) fn remove_placement(&mut self, row: &Document, remove_tags: bool) -> Result<()> {
        let id = row.get("_id").ok_or_else(invalid)?;
        let chunks = self.routing_chunks(row)?;
        let tags = if remove_tags {
            self.routing_rows("tags", |t| t.get("ns") == Some(id))?
        } else {
            Vec::new()
        };
        self.internal_write(|tx| {
            for (table, rows) in [("chunks", chunks), ("tags", tags)] {
                for row in rows {
                    tx.delete("config", table, row.get("_id").ok_or_else(invalid)?)?;
                }
            }
            tx.delete("config", "collections", id)?;
            Ok(())
        })
    }

    pub(in crate::storage) fn rename_routing_collection(
        &mut self,
        source: (&str, &str),
        target: (&str, &str),
    ) -> Result<()> {
        if !matches!(self.placement, Placement::ConfigServer) {
            return Ok(());
        }
        let row = self.routing_entry(source.0, source.1)?;
        if let Some(existing) = &row {
            replacement::idle(existing)?;
        }
        if row.is_some() && source.0 != target.0 {
            return Err(cross_database_rename(source));
        }
        self.drop_routing_collection(target.0, target.1)?;
        let Some(mut row) = row else { return Ok(()) };
        let old = row.get("_id").ok_or_else(invalid)?.clone();
        let new = format!("{}.{}", target.0, target.1);
        for mut range in self.routing_rows("tags", |t| t.get("ns") == Some(&old))? {
            range.insert("ns", &new);
            self.update_routing_row("tags", &range)?;
        }
        self.record_removal(&row)?;
        let mut chunks = self.routing_chunks(&row)?;
        let index = self.advance_ddl_version(&mut chunks, 1)?;
        self.update_routing_row("chunks", &chunks[index])?;
        let at = self.clock.timestamp()?;
        self.record_placement(&new, row.get("uuid"), at, true)?;
        row.insert("_id", new);
        row.insert("lastmodEpoch", ObjectId::new());
        row.insert("timestamp", at);
        self.internal_write(|tx| {
            tx.delete("config", "collections", &old)?;
            tx.insert("config", "collections", &row)?;
            Ok(())
        })
    }
}

impl DocumentTransaction<'_> {
    pub(in crate::storage) fn validate_shard_write(
        &mut self,
        db: &str,
        coll: &str,
        old: Option<&Document>,
        new: &Document,
    ) -> Result<()> {
        let Some(row) = self.sharded_entry(db, coll)? else {
            return Ok(());
        };
        let key = row.get_document("key").map_err(|_| invalid())?;
        let _binary = crate::collation::Collation::default().enter();
        let mut changed = false;
        for name in key.keys() {
            let path = name.as_str().ok_or_else(invalid)?;
            let after = component(new,path).ok_or_else(||{
                if old.is_some() {Error::new(54,"NotSingleValueField",format!("After applying the update to the document, the field '{path}' was found to be an array or array descendant."))}
                else {Error::new(61,"ShardKeyNotFound","Shard key cannot contain array values or array descendants.")}
            })?;
            if let Some(before) = old {
                changed |=
                    !crate::compare::compare(component(before, path).ok_or_else(invalid)?, after)?
                        .is_eq();
            }
        }
        if changed {
            if self.multi_update {
                return Err(incompatible(
                    "Multi-update operations are not allowed when updating the shard key field.",
                ));
            }
            if !crate::operation::current_command().is_some_and(|cmd| cmd.contains_key("txnNumber"))
            {
                return Err(Error::new(20,"IllegalOperation","Must run update to shard key field in a multi-statement transaction or with retryWrites: true."));
            }
        }
        Ok(())
    }

    pub(in crate::storage) fn check_unique_prefix(
        &mut self,
        db: &str,
        coll: &str,
        spec: &Document,
    ) -> Result<()> {
        if spec.get_bool("unique") != Ok(true) && spec.get_bool("prepareUnique") != Ok(true) {
            return Ok(());
        }
        if let Some(row) = self.sharded_entry(db, coll)? {
            let key = row.get_document("key").map_err(|_| invalid())?;
            if !preserves_uniqueness(spec, key)? {
                return Err(Error::new(
                    67,
                    "CannotCreateIndex",
                    format!(
                        "cannot create unique index over {} with shard key pattern {}",
                        format_key(spec.get_document("key").map_err(|_| invalid())?)?,
                        format_key(key)?
                    ),
                ));
            }
        }
        Ok(())
    }

    pub(in crate::storage) fn retain_shard_index(
        &mut self,
        db: &str,
        coll: &str,
        meta: &Collection,
        removed: &mut Vec<[u8; 12]>,
        wildcard: bool,
    ) -> Result<bool> {
        let Some(row) = self.sharded_entry(db, coll)? else {
            return Ok(false);
        };
        let key = row.get_document("key").map_err(|_| invalid())?;
        if id_key(key) || hashed(key) {
            return Ok(true);
        }
        let mut dropping_support = false;
        for index in &meta.indexes {
            if self.compatible_index(index, key)? {
                if wildcard {
                    removed.retain(|id| *id != index.id);
                    continue;
                }
                if !removed.contains(&index.id) {
                    return Ok(true);
                }
                dropping_support = true;
            }
        }
        if dropping_support {
            return Err(Error::new(
                370,
                "CannotDropShardKeyIndex",
                "Cannot drop the only compatible index for this collection's shard key",
            ));
        }
        Ok(true)
    }
}

// A missing scalar maps to BSON null. An array anywhere along the path
// prevents uniquely targeting a document. Arrays below a terminal object
// are legal because the entire object is the key.
pub(super) fn component<'a>(doc: &'a Document, path: &str) -> Option<&'a Bson> {
    let mut parts = path.split('.');
    let mut value = doc.get(parts.next()?).unwrap_or(&Bson::Null);
    for part in parts {
        if matches!(value, Bson::Array(_)) {
            return None;
        }
        value = value
            .as_document()
            .and_then(|d| d.get(part))
            .unwrap_or(&Bson::Null);
    }
    (!matches!(value, Bson::Array(_))).then_some(value)
}
