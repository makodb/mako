//! Reshard on a single data owner. Select the layout at admission. Retain
//! the selected bounds across restart, but check every document again when
//! committing, since the source remains writable while the operation runs.
use super::*;
use crate::{
    compare::compare_documents as compare,
    router::{
        collection::{bound, bucket_key, format_key, shard_index, validate_key},
        replacement::Admission,
        reshard::Reshard,
    },
};

mod ranges;

pub(super) struct Plan {
    pub points: Vec<Document>,
    pub index: Document,
}

fn options(message: impl Into<String>) -> Error {
    Error::new(72, "InvalidOptions", message)
}
const RECIPIENT: &str = "Recipient shard config reached an unrecoverable error";

impl DocumentTransaction<'_> {
    pub(crate) fn begin_reshard(
        &mut self,
        db: &str,
        logical: &str,
        request: &Reshard<'_>,
        millis: i64,
    ) -> Result<Admission> {
        let _binary = crate::collation::Collation::default().enter();
        let bucket = self.index_bucket(db, logical)?;
        let physical;
        let name = if bucket.is_some() {
            physical = format!("{}{logical}", crate::timeseries::PREFIX);
            physical.as_str()
        } else {
            logical
        };
        if let Some(uuid) = request.uuid {
            if !self
                .collection_read_identity(db, name)?
                .is_some_and(|(_, current)| current == uuid)
            {
                let actual = self.uuid_name(db, uuid)?;
                return Err(Error::new(361,"CollectionUUIDMismatch","Collection UUID does not match that specified")
                    .with_details(doc!{"db":db,"collectionUUID":uuid,"expectedCollection":logical,"actualCollection":actual}));
            }
        }
        let row = self.routing_entry(db, name)?.ok_or_else(|| {
            Error::new(
                26,
                "NamespaceNotFound",
                format!("Expected collection {} to be tracked", request.ns),
            )
        })?;
        let args = &request.args;
        if let Some(same) = self.repeat_replacement(&row, "reshardCollection", args)? {
            return Ok(same);
        }
        if row.get_bool("unsplittable") == Ok(true) {
            return Err(Error::new(
                118,
                "NamespaceNotSharded",
                "Collection has to be a sharded collection.",
            ));
        }
        if args.get_bool("unique") == Ok(true) {
            return Err(Error::bad_value("The unique field must be false"));
        }
        if let Ok(collation) = args.get_document("collation") {
            if crate::collation::Collation::parse(collation)?
                .spec()
                .is_some()
            {
                return Err(Error::bad_value(format!("The collation for reshardCollection must be {{locale: 'simple'}}, but found: {}",format_key(collation)?)));
            }
        } else if row.contains_key("defaultCollation") {
            return Err(Error::bad_value(
                "reshardCollection requires explicit simple collation for a collection with a non-simple default collation",
            ));
        }
        if args.contains_key("_presetReshardedChunks") {
            return Err(Error::bad_value("Test commands must be enabled when a value is provided for field: _presetReshardedChunks"));
        }
        if let Err(error) = validate_key(request.key) {
            return self.rejected_replacement(&row, error);
        }
        let series = bucket.as_ref().map(|bucket| &bucket.series);
        let key = match series {
            Some(series) => bucket_key(request.key, series)?,
            None => request.key.clone(),
        };
        let ns = row.get_str("_id").map_err(|_| invalid())?;
        let zones = ranges::zones(args, !self.zones(ns)?.is_empty())?;
        let distribution = ranges::distribution(args, &key)?;
        if compare(row.get_document("key").map_err(|_| invalid())?, &key)?.is_eq()
            && args.get_bool("forceRedistribution") != Ok(true)
        {
            return Ok(Admission::Done(doc! {"ok":1.0}));
        }
        let layout = ranges::Layout {
            key: &key,
            count: args.get_i64("numInitialChunks").unwrap_or(90),
            zones: &zones,
            distribution: distribution.as_deref(),
        };
        let points = match layout.points(self, db, name) {
            Ok(points) => points,
            Err(e) if matches!(e.code, 72 | 405 | 16634 | 4952602 | 4952606 | 28747) => {
                return self.rejected_replacement(&row, e)
            }
            Err(e) => return Err(e),
        };
        let plan = Plan {
            points,
            index: shard_index(request.key, false, series)?,
        };
        self.admit_replacement(
            row,
            "reshardCollection",
            key,
            args.clone(),
            millis,
            Some(plan),
        )
    }

    pub(super) fn check_reshard_records(
        &mut self,
        db: &str,
        name: &str,
        key: &Document,
    ) -> Result<()> {
        // STO streaming scans must finish before this transaction stages
        // catalog or index writes. The write gate stays held throughout.
        self.visit_documents_after(
            db,
            name,
            None,
            ScanOrder::Natural(false).into(),
            |_, record| {
                if key.keys().any(|f| {
                    f.as_str()
                        .and_then(|k| sharded::component(&record, k))
                        .is_none()
                }) {
                    return Err(Error::new(
                        61,
                        "ShardKeyNotFound",
                        "Shard key cannot contain array values or array descendants.",
                    )
                    .with_context("Executor error during getMore"));
                }
                Ok(true)
            },
        )
        .map_err(|e| e.with_context(RECIPIENT))?;
        Ok(())
    }

    pub(super) fn install_reshard_index(
        &mut self,
        db: &str,
        name: &str,
        key: &Document,
        meta: &Collection,
        job: &Document,
    ) -> Result<()> {
        let result = self.prepare_reshard_index(db, name, key, meta, job);
        result.map_err(|e| e.with_context(RECIPIENT))
    }

    fn prepare_reshard_index(
        &mut self,
        db: &str,
        name: &str,
        key: &Document,
        meta: &Collection,
        job: &Document,
    ) -> Result<()> {
        let mut supported = sharded::id_key(key);
        let mut unusable = false;
        for index in &meta.indexes {
            let spec = &index.spec;
            let pattern = spec.get_document("key").map_err(|_| invalid())?;
            if !sharded::preserves_uniqueness(spec, key)? {
                let collation = spec
                    .get_document("collation")
                    .map_or_else(|_| Ok("{}".to_owned()), format_key)?;
                return Err(options(format!("can't shard collection '{db}.{name}' with unique index on {}, proposed shard key {} and collation {collation}. Uniqueness can't be maintained unless shard key is a prefix and has simple collation",format_key(pattern)?,format_key(key)?)));
            }
            if self.compatible_index(index, key)? {
                supported = true;
            } else if sharded::prefix(pattern, key, true)?
                && spec.get_bool("sparse") != Ok(true)
                && !spec.contains_key("collation")
            {
                unusable = true;
            }
        }
        if supported {
            return Ok(());
        }
        if unusable {
            return Err(index_error(meta, name, key)?);
        }
        let spec = job.get_document("shardKeyIndex").map_err(|_| invalid())?;
        self.build_placement_index(db, name, spec)?;
        let updated = self.metadata(db, name, false)?.ok_or_else(invalid)?;
        for index in &updated.indexes {
            if self.compatible_index(index, key)? {
                return Ok(());
            }
        }
        Err(index_error(&updated, name, key)?)
    }

    pub(super) fn install_reshard_zones(&mut self, ns: &str, job: &Document) -> Result<()> {
        let args = job.get_document("arguments").map_err(|_| invalid())?;
        let zones = ranges::zones(args, false)?;
        self.internal_write(|tx|{
            for zone in zones{
                let tag=zone.get_str("zone").map_err(|_|invalid())?;
                tx.insert("config","tags",&doc!{"_id":ObjectId::new(),"ns":ns,"min":&zone["min"],"max":&zone["max"],"tag":tag})?;
            }
            Ok(())
        })
    }
}

pub(super) fn index_error(meta: &Collection, name: &str, key: &Document) -> Result<Error> {
    let mut message = String::from("couldn't find valid index for shard key");
    let id = meta.identifier_spec();
    let ordinary_id = (!meta.clustered() && !meta.idless(name)).then_some(&id);
    for spec in ordinary_id.into_iter().chain(
        meta.indexes
            .iter()
            .filter(|i| i.build.is_none())
            .map(|i| &i.spec),
    ) {
        if spec.get_bool("hidden") == Ok(true) {
            continue;
        }
        let name = spec.get_str("name").map_err(|_| invalid())?;
        let mut reasons = Vec::new();
        if spec.contains_key("partialFilterExpression") {
            reasons.push("Index key is partial.");
        }
        if spec.get_bool("sparse") == Ok(true) {
            reasons.push("Index key is sparse.");
        }
        if spec.contains_key("collation") {
            reasons.push("Index has a non-simple collation.");
        }
        if !sharded::prefix(spec.get_document("key").map_err(|_| invalid())?, key, true)? {
            reasons.push("Shard key is not a prefix of index key.");
        }
        if reasons.is_empty() {
            reasons.push("Index key is multikey.");
        }
        let reason = reasons.join(" ");
        message.push_str(&format!(
            "\nIndex {name} cannot be used for sharding because: {reason}"
        ));
    }
    Ok(options(message))
}
