//! Extending a shard key preserves chunk identities and placement history.
//! The collection gets a new epoch. Chunk and zone bounds change atomically.
use super::*;
use crate::router::collection::{format_key, validate_key, Refine};

fn extend(row: &mut Document, old: &Document, key: &Document) -> Result<()> {
    for edge in ["min", "max"] {
        let bound = row.get_document_mut(edge).map_err(|_| invalid())?;
        let upper = edge == "max" && bound.values().all(|v| matches!(v, Bson::MaxKey));
        for field in key.keys().skip(old.len()) {
            bound.insert(
                field.clone(),
                if upper { Bson::MaxKey } else { Bson::MinKey },
            );
        }
    }
    Ok(())
}

impl DocumentTransaction<'_> {
    // MongoDB suspends and resumes migrations around DDL. Each transition
    // advances the current owner's highest version, including when the
    // subsequent index eligibility check rejects the operation.
    pub(super) fn advance_ddl_version(
        &mut self,
        chunks: &mut [Document],
        by: u32,
    ) -> Result<usize> {
        let (i, latest) = chunks
            .iter_mut()
            .enumerate()
            .max_by_key(|(_, c)| {
                c.get_timestamp("lastmod")
                    .ok()
                    .map(|t| (t.time, t.increment))
            })
            .ok_or_else(invalid)?;
        let mut version = latest.get_timestamp("lastmod").map_err(|_| invalid())?;
        version.increment = version
            .increment
            .checked_add(by)
            .ok_or_else(|| Error::new(15, "Overflow", "chunk version overflow"))?;
        latest.insert("lastmod", version);
        Ok(i)
    }

    pub(crate) fn start_coll_mod(&mut self, db: &str, coll: &str) -> Result<()> {
        let physical;
        let name = if self.physical_bucket_exists(db, coll)? {
            physical = format!("{}{coll}", crate::timeseries::PREFIX);
            physical.as_str()
        } else {
            coll
        };
        if let Some(row) = self.sharded_entry(db, name)? {
            replacement::idle(&row)?;
            let mut chunks = self.routing_chunks(&row)?;
            let i = self.advance_ddl_version(&mut chunks, 2)?;
            self.update_routing_row("chunks", &chunks[i])?;
        }
        Ok(())
    }

    fn check_refinement(
        &mut self,
        meta: &Collection,
        request: &Refine<'_>,
        unique: bool,
    ) -> Result<()> {
        let ns = request.ns;
        let key = request.key;
        let mut supported = false;
        let mut diagnostic = String::new();
        let mut matches_prefix = false;
        for index in &meta.indexes {
            let spec = &index.spec;
            let pattern = spec.get_document("key").map_err(|_| invalid())?;
            if !sharded::preserves_uniqueness(spec, key)? {
                return Err(Error::new(72,"InvalidOptions",format!(
                 "can't shard collection '{ns}' with unique index on {}, proposed shard key {} and collation {{}}. Uniqueness can't be maintained unless shard key is a prefix and has simple collation",
                 format_key(pattern)?,format_key(key)?)));
            }
            if !sharded::prefix(pattern, key, true)? {
                continue;
            }
            let name = spec.get_str("name").map_err(|_| invalid())?;
            let why = if spec.get_bool("sparse") == Ok(true) {
                Some("Index key is sparse.")
            } else if spec.contains_key("partialFilterExpression") {
                Some("Index is partial.")
            } else if spec.contains_key("collation") {
                Some("Index has a non-simple collation.")
            } else {
                None
            };
            if let Some(reason) = why {
                diagnostic.push_str(&format!(
                    " Index name: \"{name}\" cannot be used for sharding because [ {reason} ]"
                ));
                continue;
            }
            matches_prefix = true;
            if self.compatible_index(index, key)?
                && (!unique
                    || !request.enforce
                    || (spec.get_bool("unique") == Ok(true) && pattern.len() == key.len()))
            {
                supported = true;
            }
        }
        if supported {
            return Ok(());
        }
        if matches_prefix {
            let mut message=String::from("couldn't find valid index for shard key\nIndex _id_ cannot be used for sharding because: Shard key is not a prefix of index key.");
            for index in &meta.indexes {
                let spec = &index.spec;
                if spec.get_bool("hidden") == Ok(true) {
                    continue;
                }
                let pattern = spec.get_document("key").map_err(|_| invalid())?;
                let reason = if sharded::prefix(pattern, key, true)? {
                    "Index key is multikey."
                } else {
                    "Shard key is not a prefix of index key."
                };
                let name = spec.get_str("name").map_err(|_| invalid())?;
                message.push_str(&format!(
                    "\nIndex {name} cannot be used for sharding because: {reason}"
                ));
            }
            return Err(Error::new(72, "InvalidOptions", message));
        }
        Err(Error::new(72,"InvalidOptions",format!("Please create an index that starts with the proposed shard key before refining the collection's shard key. {diagnostic}")))
    }

    pub(crate) fn refine(&mut self, request: &Refine<'_>) -> Result<Document> {
        let _binary = crate::collation::Collation::default().enter();
        let (db, logical) = request.ns.split_once('.').unwrap_or((request.ns, ""));
        if db.is_empty() {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                " is not a valid db name",
            ));
        }
        self.database_version(db)?;
        let bucket;
        let name = if self.physical_bucket_exists(db, logical)? {
            bucket = format!("{}{logical}", crate::timeseries::PREFIX);
            bucket.as_str()
        } else {
            logical
        };
        let ns = format!("{db}.{name}");
        let meta = self.catalog_entry(db, name)?.ok_or_else(|| {
            Error::new(
                26,
                "NamespaceNotFound",
                format!("RefineCollectionShardKey: collection {ns} does not exists"),
            )
        })?;
        let mut row = self.sharded_entry(db, name)?.ok_or_else(|| {
            Error::new(
                118,
                "NamespaceNotSharded",
                format!("Can't execute refineCollectionShardKey on unsharded collection {ns}"),
            )
        })?;
        replacement::idle(&row)?;
        let old = row.get_document("key").map_err(|_| invalid())?;
        let key = request.key;
        validate_key(key)?;
        if !sharded::prefix(key, old, true)? {
            return Err(Error::new(72,"InvalidOptions",format!(
                "refineCollectionShardKey shard key {} does not extend the current shard key {}",format_key(key)?,format_key(old)?)));
        }
        if old.len() == key.len() {
            return Ok(doc! {"ok":1.0});
        }
        let unique = row.get_bool("unique").map_err(|_| invalid())?;
        let mut chunks = self.routing_chunks(&row)?;
        let latest = self.advance_ddl_version(&mut chunks, 2)?;
        if let Err(error) = self.check_refinement(&meta, request, unique) {
            if error.code != 72 {
                return Err(error);
            }
            let flag = if request.enforce {
                ""
            } else {
                ", enforceUniquenessCheck: false"
            };
            // No other writes have run. Commit only the version change.
            self.update_routing_row("chunks", &chunks[latest])?;
            return Ok(error.with_context(&format!(
                "Failed command {{ _shardsvrValidateShardKeyCandidate: \"{ns}\", key: {}{flag} }} for database '{db}' on shard 'config'",format_key(key)?)).response());
        }
        for mut chunk in chunks {
            extend(&mut chunk, old, key)?;
            chunk.remove("jumbo");
            self.update_routing_row("chunks", &chunk)?;
        }
        for mut tag in self.routing_rows("tags", |d| d.get_str("ns") == Ok(ns.as_str()))? {
            extend(&mut tag, old, key)?;
            self.update_routing_row("tags", &tag)?;
        }
        row.insert("key", key);
        row.insert("lastmodEpoch", ObjectId::new());
        row.insert("timestamp", self.clock.timestamp()?);
        self.update_routing_row("collections", &row)?;
        Ok(doc! {"ok":1.0})
    }
}
