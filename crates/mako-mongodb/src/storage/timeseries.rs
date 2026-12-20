//! Bucket collection, implicit view and default index share the same commit.
use super::*;
use crate::timeseries::{is_bucket, Series, PREFIX};
use crate::view::Definition;

pub(super) struct Bucket {
    pub(super) metadata: Collection,
    pub(super) series: Series,
}

impl Store {
    pub(crate) fn write_series(
        &self,
        worker: &mut Worker,
        db: &str,
        name: &str,
    ) -> Result<Option<crate::timeseries::write::Target>> {
        if !self.has_clustered.load(AtomicOrdering::Acquire) || name.starts_with("system.") {
            return Ok(None);
        }
        self.read_transaction(worker, |tx| {
            tx.logical_bucket(db, name)?
                .map(|bucket| {
                    Ok(crate::timeseries::write::Target {
                        ordering: bucket.metadata.ordering()?,
                        physical: format!("{PREFIX}{name}"),
                        generation: bucket.metadata.generation,
                        series: bucket.series,
                    })
                })
                .transpose()
        })
    }
}

impl Bucket {
    pub(super) fn from_view(view: &Definition, metadata: Collection) -> Result<Option<Self>> {
        if view.source.strip_prefix(PREFIX) != Some(view.name.as_str()) {
            return Ok(None);
        }
        let Some(options) = metadata.options.get("timeseries") else {
            return Ok(None);
        };
        let series = Series::parse(options)?;
        if view.pipeline != series.view(&view.name, metadata.collation()).pipeline
            || view.collation.as_ref() != metadata.collation()
        {
            return Ok(None);
        }
        Ok(Some(Self { metadata, series }))
    }

    pub(super) fn information(&self, name: &str) -> Document {
        let mut options = self.metadata.options.clone();
        options.remove("validator");
        options.remove("clusteredIndex");
        doc! {"name":name, "type":"timeseries", "options":options, "info":{"readOnly":false}}
    }
}

impl DocumentTransaction<'_> {
    /// Check the rounded start, even on direct writes to the bucket namespace.
    /// The maximum measurement can cross the boundary within the same bucket.
    pub(super) fn check_bucket_time(
        &mut self,
        db: &str,
        name: &str,
        metadata: &Collection,
        bucket: &Document,
    ) -> Result<()> {
        let in_range = || {
            let time = metadata
                .options
                .get_document("timeseries")
                .ok()?
                .get_str("timeField")
                .ok()?;
            let start = bucket
                .get_document("control")
                .ok()?
                .get_document("min")
                .ok()?
                .get_datetime(time)
                .ok()?
                .timestamp_millis();
            let seconds = i32::try_from(start.div_euclid(1000)).ok()?;
            let id = bucket.get_object_id("_id").ok()?;
            (seconds >= 0 && id.bytes()[..4] == seconds.to_be_bytes()).then_some(())
        };
        if in_range().is_none() {
            let mut latest = self
                .lookup_collection(db, name)?
                .expect("writing existing bucket");
            latest.extended_range = true;
            self.inner
                .put(self.table, &catalog_key(db, name)?, &latest.encode()?)?;
        }
        Ok(())
    }

    pub(super) fn view_information(
        &mut self,
        database: &str,
        view: &Definition,
    ) -> Result<Document> {
        Ok(match self.bucket_for_view(database, view)? {
            Some(bucket) => bucket.information(&view.name),
            None => view.information(false),
        })
    }

    /// An arbitrary view referring to a bucket collection cannot acquire
    /// write access through that reference. Require the exact paired name,
    /// unpack pipeline, locale and a canonical time-series catalog entry.
    pub(super) fn bucket_for_view(
        &mut self,
        db: &str,
        view: &Definition,
    ) -> Result<Option<Bucket>> {
        if view.source.strip_prefix(PREFIX) != Some(view.name.as_str()) {
            return Ok(None);
        }
        let Some(metadata) = self.catalog_entry(db, &view.source)? else {
            return Ok(None);
        };
        Bucket::from_view(view, metadata)
    }

    pub(crate) fn is_timeseries_view(&mut self, db: &str, view: &Definition) -> Result<bool> {
        Ok(self.bucket_for_view(db, view)?.is_some())
    }

    pub(super) fn logical_bucket(&mut self, db: &str, name: &str) -> Result<Option<Bucket>> {
        let Some(view) = self.view_definition(db, name)? else {
            return Ok(None);
        };
        self.bucket_for_view(db, &view)
    }

    /// Index catalogs follow the physical bucket even when the implicit
    /// view has not yet been created during a restore.
    pub(crate) fn physical_bucket_exists(&mut self, db: &str, name: &str) -> Result<bool> {
        Ok(self.index_bucket(db, name)?.is_some())
    }

    pub(super) fn index_bucket(&mut self, db: &str, name: &str) -> Result<Option<Bucket>> {
        if is_bucket(name) {
            return Ok(None);
        }
        let source = format!("{PREFIX}{name}");
        let Some(metadata) = self.catalog_entry(db, &source)? else {
            return Ok(None);
        };
        let Some(value) = metadata.options.get("timeseries") else {
            return Ok(None);
        };
        let series = Series::parse(value)?;
        crate::operation::resolved_source(db, name, &source);
        Ok(Some(Bucket { metadata, series }))
    }

    pub(crate) fn create_timeseries(
        &mut self,
        db: &str,
        name: &str,
        series: &Series,
        options: &crate::collection_validation_options::Options,
        context: &crate::expression::Context,
    ) -> Result<()> {
        let conflict = |message| Error::new(48, "NamespaceExists", message);
        if let Some(view) = self.view_definition(db, name)? {
            let Some(bucket) = self.bucket_for_view(db, &view)? else {
                return Err(conflict(format!("A view already exists. NS: {db}.{name}")));
            };
            if bucket.metadata.options != options.information(None) {
                return Err(conflict(format!(
                    "A timeseries collection already exists. NS: {db}.{name}"
                )));
            }
            return Ok(());
        }
        if self.lookup_collection(db, name)?.is_some() {
            return Err(conflict(format!("Collection {db}.{name} already exists.")));
        }
        let definition = (!is_bucket(name)).then(|| series.view(name, options.collation.as_ref()));
        let bucket = definition
            .as_ref()
            .map_or(name, |view| view.source.as_str());
        if self.view_definition(db, bucket)?.is_some() {
            return Err(conflict(format!(
                "A view already exists. NS: {db}.{bucket}"
            )));
        }
        if let Some(existing) = self.lookup_collection(db, bucket)? {
            if existing.options != options.information(None) {
                return Err(conflict(format!(
                    "Bucket Collection already exists. NS: {db}.{bucket}. UUID: {}",
                    existing.uuid
                )));
            }
        } else {
            self.create_validated_collection(db, bucket, options, context)?;
            if let Some(index) = series.default_index()? {
                self.create_empty_indexes(db, bucket, &[index])?;
            }
        }
        if let Some(view) = definition {
            let mut views = self.view_definitions(db)?;
            views.insert(view.name.clone(), view);
            crate::view::validate_graph(db, name, &views)?;
            self.insert(db, "system.views", &views[name].document(db))?;
        }
        Ok(())
    }

    pub(crate) fn modify_timeseries(
        &mut self,
        db: &str,
        view: &Definition,
        request: &crate::index_modify::Request,
    ) -> Result<Option<Document>> {
        let Some(Bucket {
            mut metadata,
            mut series,
        }) = self.bucket_for_view(db, view)?
        else {
            return Ok(None);
        };
        if let Some(change) = &request.series {
            let window = change.transition(series.window)?;
            if series.window != window {
                series.window = window;
                metadata.options.insert("timeseries", series.options());
                metadata.order = crate::catalog::CatalogOrder::Updated;
                self.inner.put(
                    self.table,
                    &catalog_key(db, &view.source)?,
                    &metadata.encode()?,
                )?;
                // A custom interval and a preset can have the same span.
                // The stored view only needs the span and field names.
                let definition = series.view(&view.name, metadata.collation());
                if view.pipeline != definition.pipeline {
                    self.drop_view(db, &view.name)?;
                    self.insert(db, "system.views", &definition.document(db))?;
                }
                self.cache_invalidations
                    .push(crate::plan_cache::Invalidation::Collection(
                        db.into(),
                        view.source.clone(),
                    ));
            }
            return Ok(Some(doc! {"ok":1.0}));
        }
        if request.view.pipeline.is_some() {
            return Err(crate::index_modify::invalid(
                "option only supported on a view: pipeline",
            ));
        }
        let options = &request.validation;
        for (name, present) in [
            ("validator", options.validator.is_some()),
            ("validationLevel", options.level.is_some()),
            ("validationAction", options.action.is_some()),
            (
                crate::collection_validation_options::IMAGES,
                options.images.is_some(),
            ),
        ] {
            if present {
                return Err(crate::index_modify::invalid(format!(
                    "option not supported on a time-series collection: {name}"
                )));
            }
        }
        self.modify_collection(db, &view.source, request).map(Some)
    }

    pub(crate) fn drop_namespace(&mut self, db: &str, name: &str) -> Result<Document> {
        if crate::router::active()
            && (crate::router::unregistered(db) || !self.known_database(db)?)
        {
            return Ok(doc! {"ok":1.0});
        }
        let logical = name.strip_prefix(PREFIX).unwrap_or(name);
        if self.logical_bucket(db, logical)?.is_some() {
            self.drop_view(db, logical)?;
            let bucket = format!("{PREFIX}{logical}");
            crate::operation::resolved_source(
                db,
                name,
                if name == logical { &bucket } else { logical },
            );
            let count = self
                .drop_collection_index_count(db, &bucket)?
                .expect("paired bucket");
            return Ok(doc! {"nIndexesWas":count as i32, "ns":format!("{db}.{logical}"),"ok":1.0});
        }
        if crate::router::active() {
            // A zone can predate both collection and routing table.
            let ns = format!("{db}.{name}");
            self.drop_zones(|candidate| candidate == ns)?;
        }
        if self.drop_view(db, name)? {
            return Ok(doc! {"ok":1.0,"ns":format!("{db}.{name}")});
        }
        // An explicit create on the physical name can leave a bucket
        // without a view. Either spelling of drop removes this orphan.
        let bucket = format!("{PREFIX}{logical}");
        if (is_bucket(name) || self.lookup_collection(db, name)?.is_none())
            && self
                .catalog_entry(db, &bucket)?
                .is_some_and(|m| m.options.contains_key("timeseries"))
        {
            let count = self
                .drop_collection_index_count(db, &bucket)?
                .expect("orphan bucket");
            return Ok(doc! {"nIndexesWas":count as i32,"ok":1.0});
        }
        Ok(
            if let Some(indexes) = self.drop_collection_index_count(db, name)? {
                doc! { "nIndexesWas": indexes as i32, "ns": format!("{db}.{name}"),"ok":1.0 }
            } else {
                doc! { "ok": 1.0 }
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{collection_validation_options::Options, index_modify::Request};

    #[test]
    fn paired_timeseries_catalog_commits_and_reopens_atomically() {
        let directory = tempfile::tempdir().unwrap();
        let db = "ts";
        let physical = "system.buckets.room";
        let uuid = {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            let mut options = Options::default();
            let series = Series::parse(&Bson::Document(
                doc! {"timeField":"at","metaField":"sensor"},
            ))
            .unwrap();
            crate::timeseries::create::configure(
                &Document::new(),
                db,
                "room",
                &series,
                &mut options,
            )
            .unwrap();
            store
                .transaction(&mut worker, |tx| {
                    tx.create_timeseries(
                        db,
                        "room",
                        &series,
                        &options,
                        &store.expression_context(),
                    )?;
                    let view = tx.view_definition(db, "room")?.unwrap();
                    let request = Request::parse(
                        &doc! {"collMod":"room","timeseries":{"granularity":"minutes"},"$db":db},
                    )?;
                    tx.modify_timeseries(db, &view, &request)?.unwrap();
                    let bucket = tx.logical_bucket(db, "room")?.unwrap();
                    assert_eq!(bucket.series.window.span(), 86400);
                    Ok(bucket.metadata.uuid)
                })
                .unwrap()
        };
        {
            let store = Store::open(directory.path()).unwrap();
            let mut worker = store.attach_worker().unwrap();
            let failure: Result<()> = store.transaction(&mut worker, |tx| {
                let view = tx.view_definition(db, "room")?.unwrap();
                let request = Request::parse(
                    &doc! {"collMod":"room","timeseries":{"granularity":"hours"},"$db":db},
                )?;
                tx.modify_timeseries(db, &view, &request)?.unwrap();
                assert_eq!(
                    tx.logical_bucket(db, "room")?.unwrap().series.window.span(),
                    2592000
                );
                tx.drop_namespace(db, physical)?;
                assert!(tx.view_definition(db, "room")?.is_none());
                assert!(tx.catalog_entry(db, physical)?.is_none());
                Err(Error::bad_value("roll back the DDL"))
            });
            assert_eq!(failure.unwrap_err().code, 2);
        }
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                let bucket = tx.logical_bucket(db, "room")?.unwrap();
                assert_eq!(bucket.series.window.span(), 86400);
                assert_eq!(bucket.metadata.uuid, uuid);
                assert_eq!(bucket.metadata.indexes.len(), 1);
                let index = bucket
                    .series
                    .logical_index(bucket.metadata.indexes[0].information())
                    .unwrap();
                assert_eq!(
                    index.get_document("key").unwrap(),
                    &doc! {"sensor":1,"at":1}
                );
                assert_eq!(
                    tx.drop_namespace(db, physical)?.get_i32("nIndexesWas"),
                    Ok(1)
                );
                assert!(tx.view_definition(db, "room")?.is_none());
                assert!(tx.catalog_entry(db, physical)?.is_none());
                Ok(())
            })
            .unwrap();
    }
}
