//! Snapshot the destination before consuming the source. Replace physical
//! buckets, their indexes and the paired view in one write transaction.
use super::{timeseries::Bucket, timeseries_insert::Directory, *};
use crate::{
    catalog::Snapshot,
    collection_validation_options::Options,
    timeseries::{create::configure_bucket, Series, Specification, PREFIX},
};

pub(crate) struct SeriesOutput {
    series: Series,
    original: Option<Vec<u8>>,
    paired: bool,
}

#[cfg(target_os = "linux")]
impl SeriesOutput {
    pub(crate) fn publication_state(&self) -> (&[u8], bool) {
        (self.original.as_deref().unwrap_or_default(), self.paired)
    }
}

fn changed() -> Error {
    Error::new(
        125,
        "CommandFailed",
        "$out target collection or indexes changed during aggregation",
    )
}

impl DocumentTransaction<'_> {
    pub(crate) fn series_output(
        &mut self,
        db: &str,
        target: &str,
        requested: Option<&Specification>,
    ) -> Result<Option<SeriesOutput>> {
        if requested.is_none() && !self.has_clustered.load(AtomicOrdering::Acquire) {
            return Ok(None);
        }
        let view = self.view_definition(db, target)?;
        let current = if let Some(view) = &view {
            self.bucket_for_view(db, view)?
        } else if requested.is_some() {
            self.index_bucket(db, target)?
        } else {
            return Ok(None);
        };
        let series = if let Some(spec) = requested {
            if (view.is_some() && current.is_none()) || self.catalog_entry(db, target)?.is_some() {
                return Err(Error::new(7268700, "Location7268700",
                    "Cannot create a time-series collection from a non time-series collection or view."));
            }
            spec.resolve(current.as_ref().map(|b| &b.series))?
        } else if let Some(bucket) = &current {
            bucket.series.clone()
        } else {
            return Ok(None);
        };
        Ok(Some(SeriesOutput {
            series,
            original: current.map(|b| b.metadata.encode()).transpose()?,
            paired: view.is_some(),
        }))
    }

    fn stage_series(
        &mut self,
        db: &str,
        target: &str,
        output: SeriesOutput,
        temporary: &str,
        context: &crate::expression::Context,
    ) -> Result<Bucket> {
        let physical = format!("{PREFIX}{target}");
        let current = self.catalog_entry(db, &physical)?;
        let view = self.view_definition(db, target)?;
        if output.paired != view.is_some()
            || self.catalog_entry(db, target)?.is_some()
            || current.as_ref().map(Collection::encode).transpose()? != output.original
        {
            return Err(changed());
        }
        if let Some(view) = view {
            if self.bucket_for_view(db, &view)?.is_none() {
                return Err(changed());
            }
        } else {
            let definition = output
                .series
                .view(target, current.as_ref().and_then(|m| m.collation()));
            definition.validate_pipeline(db, context)?;
            let mut views = self.view_definitions(db)?;
            views.insert(target.to_owned(), definition.clone());
            crate::view::validate_graph(db, target, &views)?;
            self.insert(db, "system.views", &definition.document(db))?;
        }

        let source = format!("{PREFIX}{temporary}");
        if self.lookup_collection(db, &source)?.is_some() {
            return Err(Error::new(
                48,
                "NamespaceExists",
                "temporary output collection already exists",
            ));
        }
        let specs = if let Some(current) = current {
            if current.indexes.iter().any(|idx| idx.build.is_some()) {
                return Err(Error::new(
                    12587,
                    "BackgroundOperationInProgressForNamespace",
                    "an index build is currently running for the collection",
                ));
            }
            let mut metadata = self
                .metadata_for_create(db, &source, true, true)?
                .expect("new bucket collection");
            metadata.options = current.options;
            metadata.sequence_keys = false;
            self.inner
                .put(self.table, &catalog_key(db, &source)?, &metadata.encode()?)?;
            current
                .indexes
                .into_iter()
                .map(|i| i.spec)
                .collect::<Vec<_>>()
        } else {
            let mut options = Options::default();
            configure_bucket(&output.series, &mut options);
            self.create_validated_collection(db, &source, &options, context)?;
            output.series.default_index()?.into_iter().collect()
        };
        self.create_empty_indexes(db, &source, &specs)?;
        let metadata = self
            .lookup_collection(db, &source)?
            .expect("created bucket collection");
        Ok(Bucket {
            series: output.series,
            metadata,
        })
    }
}

impl Store {
    pub(crate) fn publish_series_output(
        &self,
        worker: &mut Worker,
        db: &str,
        target: &str,
        output: SeriesOutput,
        mut snapshot: Snapshot,
    ) -> Result<()> {
        self.database.check_worker(worker)?;
        let mut gate = self.lock_gate()?;
        let mut directory = Directory::default();
        let temporary = format!("tmp.agg_out.{}", bson::Uuid::new());
        let source = format!("{PREFIX}{temporary}");
        let destination = format!("{PREFIX}{target}");
        let generation = self.transaction_under_gate(worker, &mut gate, |tx| {
            let bucket =
                tx.stage_series(db, target, output, &temporary, &self.expression_context())?;
            loop {
                crate::session_cache::check_interrupt()?;
                let (rows, more) = snapshot.page(1000)?;
                if !rows.is_empty() {
                    tx.output_measurements(db, &temporary, &bucket, &rows, &mut directory)
                        .map_err(|error| {
                            error.with_context(&format!("time-series insert failed: {db}.{source}"))
                        })?;
                }
                if !more {
                    break;
                }
            }
            crate::session_cache::check_interrupt()?;
            tx.rename_collection((db, &source), (db, &destination), true)?;
            Ok(bucket.metadata.generation)
        })?;
        self.open_buckets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .publish_output(db, target, &temporary, directory, generation);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::SnapshotWriter;
    use bson::doc;

    #[test]
    fn output_rechecks_time_series_destination_after_ddl() {
        let directory = tempfile::tempdir().unwrap();
        for store in [
            Store::in_memory().unwrap(),
            Store::open(directory.path()).unwrap(),
        ] {
            let mut worker = store.attach_worker().unwrap();
            let series = Series::parse(&Bson::Document(doc! {"timeField":"at"})).unwrap();
            let mut options = Options::default();
            configure_bucket(&series, &mut options);
            let create = |worker: &mut Worker| {
                store
                    .transaction(worker, |tx| {
                        tx.create_timeseries(
                            "db",
                            "sink",
                            &series,
                            &options,
                            &store.expression_context(),
                        )
                    })
                    .unwrap();
            };
            let capture = |worker: &mut Worker| {
                store
                    .read_transaction(worker, |tx| {
                        Ok(tx.series_output("db", "sink", None)?.unwrap())
                    })
                    .unwrap()
            };
            create(&mut worker);
            for replace in [false, true] {
                let output = capture(&mut worker);
                let changed = std::thread::scope(|scope| {
                    scope
                        .spawn(|| {
                            let mut writer = store.attach_worker().unwrap();
                            if replace {
                                store
                                    .transaction(&mut writer, |tx| tx.drop_namespace("db", "sink"))
                                    .unwrap();
                                create(&mut writer);
                            } else {
                                let index = crate::index_spec::normalize(
                                    &doc! {"key":{"control.max.at":1}, "name":"late"},
                                )
                                .unwrap();
                                store
                                    .create_indexes(
                                        &mut writer,
                                        "db",
                                        "system.buckets.sink",
                                        &[index],
                                    )
                                    .unwrap();
                            }
                            capture(&mut writer)
                        })
                        .join()
                        .unwrap()
                });
                assert_ne!(changed.original, output.original);
                let snapshot = SnapshotWriter::new().unwrap().finish().unwrap();
                let result =
                    store.publish_series_output(&mut worker, "db", "sink", output, snapshot);
                assert_eq!(result.unwrap_err().code, 125);
                assert_eq!(capture(&mut worker).original, changed.original);
            }
        }
    }
}
