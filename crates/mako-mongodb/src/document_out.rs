//! Terminal $out and $merge stages share the source snapshot. Only $out
//! publishes the entire destination in one transaction.
use super::{Context, Cursor, CursorSource};
use crate::catalog::SnapshotWriter;
use crate::{
    command::bson_type_name,
    ddl_request::{missing, unknown, wrong_type},
    error::{Error, Result},
    storage::DocumentTransaction,
};
use bson::{Bson, Document};

#[derive(Clone)]
pub(super) struct Target {
    database: String,
    collection: String,
    bypass_validation: bool,
    merge: Option<Box<super::merge::Merge>>,
    series: Option<crate::timeseries::Specification>,
}

impl Target {
    // The explain path only receives this description. The destination
    // handle and its publication methods stay outside the read executor.
    pub(super) fn explain(&self) -> Result<Document> {
        if let Some(merge) = &self.merge {
            merge.explain(&self.database, &self.collection)
        } else {
            let mut target = bson::doc! {"coll":&self.collection,"db":&self.database};
            if let Some(specification) = &self.series {
                target.insert("timeseries", specification.describe());
            }
            Ok(bson::doc! {"$out":target})
        }
    }

    pub(super) fn validate(
        &self,
        store: &crate::storage::Store,
        worker: &mut crate::storage::Worker,
    ) -> Result<()> {
        store.read_transaction(worker, |tx| {
            if let Some(merge) = &self.merge {
                merge.validate(tx, &self.database, &self.collection)?;
            }
            // A dollar sign in a database name fails at publication.
            // Opening its view catalog here would report a different error.
            if self.database.contains('$') {
                return Ok(());
            }
            if let Some(view) = tx.view_definition(&self.database, &self.collection)? {
                view.check_ordering(Some(&self.database))?;
            }
            Ok(())
        })
    }

    pub(super) fn split<'a>(
        values: &'a [Bson],
        database: &str,
        bypass_validation: bool,
        context: &crate::expression::Context,
    ) -> Result<(Option<Box<Self>>, &'a [Bson])> {
        let Some((index, name, value)) = values.iter().enumerate().find_map(|(i, stage)| {
            let stage = stage.as_document()?;
            ["$out", "$merge"]
                .into_iter()
                .find_map(|name| stage.get(name).map(|value| (i, name, value)))
        }) else {
            return Ok((None, values));
        };
        if index + 1 != values.len() {
            return Err(Error::new(
                40601,
                "Location40601",
                format!("{name} can only be the final stage in the pipeline"),
            ));
        }
        if name == "$merge" {
            let (merge, database, collection) =
                super::merge::Merge::parse(value, database, context)?;
            return Ok((
                Some(Box::new(Self {
                    database,
                    collection,
                    bypass_validation,
                    merge: Some(Box::new(merge)),
                    series: None,
                })),
                &values[..index],
            ));
        }
        let mut series = None;
        let (database, collection) = match value {
            Bson::String(name) => (database, name.as_str()),
            Bson::Document(fields) => {
                for (name, value) in fields {
                    match name.as_str() {
                        Some("coll" | "db" | "timeseries")
                            if matches!(value, Bson::Null | Bson::Undefined) =>
                        {
                            continue;
                        }
                        Some("coll" | "db") if value.as_str().is_none() => {
                            return Err(wrong_type(&format!("$out.{name}"), value, "string"));
                        }
                        Some("coll" | "db") => (),
                        Some("timeseries") => {
                            series = Some(crate::timeseries::Specification::parse(
                                value,
                                "$out.timeseries",
                            )?);
                        }
                        _ => return Err(unknown("$out", name)),
                    }
                }
                let coll = fields.get_str("coll").map_err(|_| missing("$out.coll"))?;
                let db = fields.get_str("db").map_err(|_| missing("$out.db"))?;
                (db, coll)
            }
            _ => {
                return Err(Error::new(
                    16990,
                    "Location16990",
                    format!(
                        "$out only supports a string or object argument, but found {}",
                        bson_type_name(value)
                    ),
                ))
            }
        };
        if collection.is_empty() {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("Invalid $out target namespace, {database}"),
            ));
        }
        if database.is_empty()
            || database.len() > 63
            || database.contains(['.', ' ', '/', '\\', '"', '\0', '$'])
        {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("Invalid $out target namespace, {database}.{collection}"),
            ));
        }
        crate::collection_stats::validate_namespace(database, collection)?;
        if matches!(database, "admin" | "config" | "local") {
            return Err(Error::new(
                31321,
                "Location31321",
                format!("Can't $out to internal database: {database}"),
            ));
        }
        if collection.starts_with("system.") {
            return Err(Error::new(
                17385,
                "Location17385",
                format!("Can't $out to special collection: {collection}"),
            ));
        }
        Ok((
            Some(Box::new(Self {
                database: database.to_owned(),
                collection: collection.to_owned(),
                bypass_validation,
                merge: None,
                series,
            })),
            &values[..index],
        ))
    }
}

impl Cursor {
    pub(super) fn output_target(&self) -> Option<&Target> {
        match &self.source {
            CursorSource::Aggregate { output, .. } | CursorSource::Documents { output, .. } => {
                output.as_deref()
            }
            _ => None,
        }
    }
}

impl Context {
    /// Native streaming reads require a snapshot without staged writes.
    /// Drain it into an anonymous BSON file before writing the destination.
    pub(super) fn aggregate_page(
        &mut self,
        cursor: &mut Cursor,
        batch_size: usize,
        first: bool,
        prepare: impl FnOnce(&mut Cursor, &mut DocumentTransaction<'_>) -> Result<()>,
    ) -> Result<(Vec<Document>, bool)> {
        let context = if first {
            "PlanExecutor error during aggregation"
        } else {
            "Executor error during getMore"
        };
        let write_error = |error: Error| error.with_context(context);
        let mut pending = None;
        let page = self.engine.store.read_transaction(&mut self.worker, |tx| {
            prepare(cursor, tx)?;
            let _physical = cursor.collation.enter();
            let Some(target) = cursor.output_target().cloned() else {
                return cursor.data_page(tx, batch_size, first);
            };
            // No output, including empty collection creation, until getMore.
            if batch_size == 0 {
                return Ok((Vec::new(), true));
            }
            let destination = |tx: &mut DocumentTransaction<'_>| {
                Ok(if target.merge.is_some() {
                    (None, None)
                } else if let Some(output) = tx
                    .series_output(&target.database, &target.collection, target.series.as_ref())
                    .map_err(write_error)?
                {
                    (None, Some(output))
                } else {
                    (
                        tx.output_catalog(&target.database, &target.collection)
                            .map_err(write_error)?,
                        None,
                    )
                })
            };
            let (original, series) = if let Some((origin, worker)) = self.replicated.as_deref_mut()
            {
                origin.store.read_transaction(worker, destination)?
            } else {
                destination(tx)?
            };
            let mut writer = SnapshotWriter::new().map_err(write_error)?;
            loop {
                crate::session_cache::check_interrupt()?;
                let (rows, more) = cursor.data_page(tx, 64, first)?;
                for row in rows {
                    writer.push(&row).map_err(write_error)?;
                }
                if !more {
                    break;
                }
            }
            pending = Some((
                target,
                original,
                series,
                writer.finish().map_err(write_error)?,
            ));
            Ok((Vec::new(), false))
        })?;
        if let Some((target, original, series, mut snapshot)) = pending {
            let (engine, worker) = match self.replicated.as_deref_mut() {
                Some((engine, worker)) => (&*engine, worker),
                None => (&self.engine, &mut self.worker),
            };
            if let Some(output) = series {
                engine
                    .store
                    .publish_series_output(
                        worker,
                        &target.database,
                        &target.collection,
                        output,
                        snapshot,
                    )
                    .map_err(write_error)?;
                return Ok(page);
            }
            if let Some(merge) = target.merge {
                merge
                    .publish(
                        &engine.store,
                        worker,
                        &target.database,
                        &target.collection,
                        target.bypass_validation,
                        snapshot,
                    )
                    .map_err(write_error)?;
                return Ok(page);
            }
            engine
                .store
                .transaction(worker, |tx| {
                    let database = target.database.as_str();
                    let collection = target.collection.as_str();
                    tx.bypass_document_validation(target.bypass_validation);
                    let temporary = tx.start_output(database, collection, original)?;
                    loop {
                        crate::session_cache::check_interrupt()?;
                        let (rows, more) = snapshot.page(64)?;
                        for row in rows {
                            crate::session_cache::check_interrupt()?;
                            tx.insert_output(database, &temporary, &row)?;
                        }
                        if !more {
                            break;
                        }
                    }
                    crate::session_cache::check_interrupt()?;
                    tx.rename_collection((database, &temporary), (database, collection), true)
                })
                .map_err(write_error)?;
        }
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use crate::storage::Store;
    use bson::doc;

    #[test]
    fn output_refuses_a_destination_replaced_while_reading() {
        let store = Store::in_memory().unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| tx.create_collection("db", "sink"))
            .unwrap();
        let original = store
            .read_transaction(&mut worker, |tx| tx.output_catalog("db", "sink"))
            .unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.insert("db", "new", &doc! {"_id":42})?;
                tx.rename_collection(("db", "new"), ("db", "sink"), true)
            })
            .unwrap();
        let result = store.transaction(&mut worker, |tx| tx.start_output("db", "sink", original));
        assert_eq!(result.unwrap_err().code, 125);
        let saved = store
            .read_transaction(&mut worker, |tx| tx.get("db", "sink", &42.into()))
            .unwrap();
        assert_eq!(saved, Some(doc! {"_id":42}));
    }
}
