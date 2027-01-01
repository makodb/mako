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

// output.linearizable applies to both terminal stages, before any writes.
pub(super) fn check_read_concern(command: &Document) -> Result<()> {
    if command
        .get_document("readConcern")
        .is_ok_and(|concern| concern.get_str("level") == Ok("linearizable"))
    {
        return Err(Error::new(
            72,
            "InvalidOptions",
            "Cannot use linearizable read concern with $out or $merge",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub(super) struct Target {
    database: String,
    collection: String,
    bypass_validation: bool,
    merge: Option<Box<super::merge::Merge>>,
    series: Option<crate::timeseries::Specification>,
}

impl Target {
    // A writing target is eligible for planning only. Execution explain
    // replaces $out with a non-writing terminal description.
    pub(super) fn check_explain(&self, verbosity: crate::explain::Verbosity) -> Result<()> {
        if self.merge.is_none() && verbosity != crate::explain::Verbosity::QueryPlanner {
            return Err(Error::new(
                72,
                "InvalidOptions",
                "Use queryPlanner to explain a pipeline containing $out",
            ));
        }
        Ok(())
    }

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

pub(super) enum Destination {
    Replace(Option<Vec<u8>>),
    Series(Box<crate::storage::timeseries_output::SeriesOutput>),
    Merge,
}

#[cfg(target_os = "linux")]
impl Destination {
    // Metadata includes the collection generation, UUID and index specs.
    // Send a fixed-size comparison key, even for a large index catalog.
    fn fingerprint(&self) -> Bson {
        use sha2::{Digest, Sha256};
        let mut bytes = Sha256::new();
        match self {
            Self::Replace(metadata) => {
                bytes.update([0]);
                if let Some(original) = metadata {
                    bytes.update(original);
                }
            }
            Self::Series(output) => {
                let (original, paired) = output.publication_state();
                bytes.update([1, paired as u8]);
                bytes.update(original);
            }
            Self::Merge => bytes.update([2]),
        }
        Bson::Binary(bson::Binary {
            subtype: bson::spec::BinarySubtype::Generic,
            bytes: bytes.finalize().to_vec(),
        })
    }
}

impl Target {
    fn capture(&self, tx: &mut DocumentTransaction<'_>) -> Result<Destination> {
        let db = &self.database;
        let coll = &self.collection;
        Ok(if self.merge.is_some() {
            Destination::Merge
        } else if let Some(output) = tx.series_output(db, coll, self.series.as_ref())? {
            Destination::Series(Box::new(output))
        } else {
            Destination::Replace(tx.output_catalog(db, coll)?)
        })
    }

    // Compare only visible options and index definitions across members.
    // The local generation and the physical index identifiers may differ
    // after an earlier $out that has not applied on the reader yet.
    #[cfg(target_os = "linux")]
    pub(super) fn replacement_shape(&self, destination: &Destination) -> Result<Option<Document>> {
        use sha2::{Digest, Sha256};
        let Destination::Replace(metadata) = destination else {
            return Ok(None);
        };
        let mut indexes = Sha256::new();
        let mut options = Document::new();
        if let Some(bytes) = metadata {
            let collection = crate::catalog::Collection::decode(bytes)?;
            if !collection.idless(&self.collection) {
                indexes.update(crate::codec::encode(&collection.identifier_spec())?);
            }
            for index in collection.indexes {
                indexes.update(crate::codec::encode(&index.information())?);
            }
            options = collection.options;
        }
        let hash = bson::Binary {
            subtype: bson::spec::BinarySubtype::Generic,
            bytes: indexes.finalize().to_vec(),
        };
        Ok(Some(bson::doc! {"options":options,"indexes":hash}))
    }

    #[cfg(target_os = "linux")]
    fn inspect(&self, before: &Document, destination: &Destination) -> Result<()> {
        let ns = format!("{}.{}", self.database, self.collection);
        let Some(current) = self.replacement_shape(destination)? else {
            return Err(Error::new(
                48,
                "NamespaceExists",
                format!("a view already exists with that name: {ns}"),
            ));
        };
        if before.get("options") != current.get("options") {
            let mut message=format!("collection options of target collection {ns} changed during processing. Original options: ").into_bytes();
            let original = before
                .get_document("options")
                .map_err(|_| Error::bad_value("invalid original options"))?;
            crate::bson_diagnostic::document(&mut message, original)?;
            message.extend_from_slice(b", new options: ");
            let mut new_options = Document::new();
            if let Destination::Replace(Some(raw)) = destination {
                let metadata = crate::catalog::Collection::decode(raw)?;
                new_options.insert("uuid", metadata.uuid);
                new_options.extend(metadata.options);
            }
            crate::bson_diagnostic::document(&mut message, &new_options)?;
            return Err(Error::from_bytes(125, "CommandFailed", message));
        }
        if before.get("indexes") != current.get("indexes") {
            return Err(Error::new(
                125,
                "CommandFailed",
                format!("indexes of target collection {ns} changed during processing."),
            ));
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    pub(super) fn forward(&self, destination: &Destination) -> Result<Document> {
        let mut stage = self.explain()?;
        let mut request =
            bson::doc! {"bypass":self.bypass_validation,"destination":destination.fingerprint()};
        if let Some(merge) = &self.merge {
            request.insert("constants", merge.forward(&mut stage)?);
        }
        request.insert("stage", stage);
        if let Some(spec) = crate::collation::current().spec() {
            request.insert("collation", spec.clone());
        }
        Ok(request)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn receive(
        store: &crate::storage::Store,
        worker: &mut crate::storage::Worker,
        request: &Document,
        snapshot: Option<crate::catalog::Snapshot>,
    ) -> Result<Document> {
        let invalid = || Error::bad_value("invalid terminal output stage");
        let stage = request.get_document("stage").map_err(|_| invalid())?;
        let context = match request.get_document("constants") {
            Ok(doc) => crate::expression::Context::from_output_constants(doc)?,
            Err(_) => crate::expression::Context::default(),
        };
        let collation = request
            .get_document("collation")
            .ok()
            .map(crate::collation::Collation::parse)
            .transpose()?
            .unwrap_or_default();
        let _scope = collation.enter();
        let stages = [Bson::Document(stage.clone())];
        let (Some(target), []) = Self::split(
            &stages,
            "",
            request.get_bool("bypass").map_err(|_| invalid())?,
            &context,
        )?
        else {
            return Err(invalid());
        };
        crate::replica::writable(&target.database, &target.collection)?;
        target.validate(store, worker)?;
        let destination = store.read_transaction(worker, |tx| target.capture(tx))?;
        let Some(snapshot) = snapshot else {
            let before = request.get_document("inspect").map_err(|_| invalid())?;
            if target.merge.is_some() {
                return Err(invalid());
            }
            if request.get("destination") != Some(&destination.fingerprint()) {
                target.inspect(before, &destination)?;
            }
            return Ok(bson::doc! {"ok":1.0,"destination":destination.fingerprint()});
        };
        if request.get("destination") != Some(&destination.fingerprint()) {
            return Err(Error::new(
                125,
                "CommandFailed",
                "$out target collection or indexes changed during aggregation",
            ));
        }
        let node = store.replica.get().ok_or_else(invalid)?;
        // A replacement first establishes its temporary destination with
        // the requested concern. A merge reports failure after writing,
        // and an empty merge has nothing to acknowledge.
        if target.merge.is_none() {
            node.confirm_output(store, request)?;
        } else if snapshot.is_empty() {
            return Ok(bson::doc! {"ok":1.0,"at":node.last()});
        }
        target.publish(store, worker, destination, snapshot)?;
        node.confirm_output(store, request)?;
        Ok(bson::doc! {"ok":1.0,"at":node.last()})
    }

    pub(super) fn publish(
        &self,
        store: &crate::storage::Store,
        worker: &mut crate::storage::Worker,
        destination: Destination,
        mut snapshot: crate::catalog::Snapshot,
    ) -> Result<()> {
        let database = self.database.as_str();
        let collection = self.collection.as_str();
        match destination {
            Destination::Series(output) => {
                store.publish_series_output(worker, database, collection, *output, snapshot)
            }
            Destination::Merge => self.merge.as_ref().expect("merge target").publish(
                store,
                worker,
                database,
                collection,
                self.bypass_validation,
                snapshot,
            ),
            Destination::Replace(original) => store.transaction(worker, |tx| {
                tx.bypass_document_validation(self.bypass_validation);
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
            }),
        }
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
        #[cfg(target_os = "linux")]
        let mut forwarded = None;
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
            #[allow(unused_mut)]
            let mut capture = |tx: &mut DocumentTransaction<'_>, _store: &crate::storage::Store| {
                let destination = target.capture(tx).map_err(write_error)?;
                #[cfg(target_os = "linux")]
                if let Some(node) = _store
                    .replica
                    .get()
                    .filter(|n| _store.group().is_some() && !n.writable_primary())
                {
                    forwarded = Some(
                        super::relay::Prepared::new(
                            node,
                            tx,
                            &target,
                            &destination,
                            cursor.diagnostic.output_command(),
                        )
                        .map_err(write_error)?,
                    );
                }
                Ok::<_, Error>(destination)
            };
            let destination = if let Some((origin, worker)) = self.replicated.as_deref_mut() {
                origin
                    .store
                    .read_transaction(worker, |tx| capture(tx, &origin.store))?
            } else {
                capture(tx, &self.engine.store)?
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
            pending = Some((target, destination, writer.finish().map_err(write_error)?));
            Ok((Vec::new(), false))
        })?;
        if let Some((target, destination, snapshot)) = pending {
            let (engine, worker) = match self.replicated.as_deref_mut() {
                Some((engine, worker)) => (&*engine, worker),
                None => (&self.engine, &mut self.worker),
            };
            #[cfg(target_os = "linux")]
            if let Some(request) = forwarded {
                self.forwarded_time = Some(
                    request
                        .submit(&engine.store, snapshot)
                        .map_err(write_error)?,
                );
                return Ok(page);
            }
            let writes = target.merge.is_none() || !snapshot.is_empty();
            target
                .publish(&engine.store, worker, destination, snapshot)
                .map_err(write_error)?;
            if let Some(node) = engine.store.replica.get().filter(|_| writes) {
                self.output_ack =
                    node.output_ack(&engine.store, cursor.diagnostic.output_command())?;
            }
        }
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use crate::storage::Store;
    use bson::doc;

    #[test]
    fn output_explain_permits_planning_but_rejects_execution_statistics() {
        use crate::explain::Verbosity::{AllPlansExecution, ExecutionStats, QueryPlanner};

        let context = crate::expression::Context::default();
        for stage in [
            doc! {"$out": "sink"},
            doc! {"$out": {"db":"test", "coll":"sink"}},
            doc! {"$merge": "sink"},
        ] {
            let out = stage.contains_key("$out");
            let pipeline = [bson::Bson::Document(stage)];
            let (target, _) = super::Target::split(&pipeline, "test", false, &context).unwrap();
            let target = target.unwrap();
            target.check_explain(QueryPlanner).unwrap();
            for mode in [ExecutionStats, AllPlansExecution] {
                assert_eq!(target.check_explain(mode).is_err(), out);
            }
        }
    }

    #[test]
    fn out_execution_explain_reads_the_source_without_publishing_a_destination() {
        use crate::document::{Context, Engine};
        let mut client = Context::new(Engine::new(Store::in_memory().unwrap())).unwrap();
        let mut run = |mut command: bson::Document| {
            command.insert("$db", "library");
            let reply = client.execute(&command, 5);
            assert_eq!(reply.get_f64("ok"), Ok(1.0), "{reply:?}");
            reply
        };
        run(doc! {"insert":"editions","documents":[{"_id":18},{"_id":36}]});
        run(doc! {"insert":"archive","documents":[{"_id":207}]});
        for mode in ["executionStats", "allPlansExecution"] {
            for target in ["archive", "new_archive"] {
                let reply = run(doc! {
                    "explain":{"aggregate":"editions", "cursor":{}, "pipeline":[
                        {"$match":{"_id":{"$gt":20}}}, {"$out":target}]},
                    "verbosity":mode
                });
                let stages = reply.get_array("stages").unwrap();
                let terminal = stages.last().unwrap().as_document().unwrap();
                assert_eq!(
                    terminal.get_document("$out").unwrap().get_str("coll"),
                    Ok(target)
                );
                assert_eq!(terminal.get_i64("nReturned"), Ok(0));
                assert_eq!(stages[0].as_document().unwrap().get_i64("nReturned"), Ok(1));
            }
        }
        for (collection, expected) in [("editions", vec![18, 36]), ("archive", vec![207])] {
            let reply = run(doc! {"find":collection,"sort":{"_id":1}});
            let batch = reply
                .get_document("cursor")
                .unwrap()
                .get_array("firstBatch")
                .unwrap();
            let ids: Vec<_> = batch
                .iter()
                .map(|v| v.as_document().unwrap().get_i32("_id").unwrap())
                .collect();
            assert_eq!(ids, expected);
        }
        let reply = run(doc! {"listCollections":1,"filter":{"name":"new_archive"}});
        assert!(reply
            .get_document("cursor")
            .unwrap()
            .get_array("firstBatch")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn output_read_concern_rejects_linearizable() {
        super::check_read_concern(&doc! {}).unwrap();
        for level in ["local", "available", "majority"] {
            super::check_read_concern(&doc! {"readConcern": {"level": level}}).unwrap();
        }
        assert!(
            super::check_read_concern(&doc! {"readConcern": {"level": "linearizable"}}).is_err()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn output_rechecks_forwarded_catalog_after_index_or_collection_change() {
        let store = Store::in_memory().unwrap();
        let mut worker = store.attach_worker().unwrap();
        store
            .transaction(&mut worker, |tx| {
                tx.insert("db", "sink", &doc! {"_id":1}).map(|_| ())
            })
            .unwrap();
        let target = super::Target {
            database: "db".into(),
            collection: "sink".into(),
            merge: None,
            series: None,
            bypass_validation: false,
        };
        for reindex in [true, false] {
            let before = store
                .read_transaction(&mut worker, |tx| target.capture(tx))
                .unwrap();
            let request = target.forward(&before).unwrap();
            if reindex {
                let index = crate::index_spec::normalize(&doc! {"key":{"v":1},"name":"v"}).unwrap();
                store
                    .create_indexes(&mut worker, "db", "sink", &[index])
                    .unwrap();
            } else {
                store
                    .transaction(&mut worker, |tx| {
                        tx.insert("db", "new", &doc! {"_id":2})?;
                        tx.rename_collection(("db", "new"), ("db", "sink"), true)
                    })
                    .unwrap();
            }
            let empty = super::SnapshotWriter::new().unwrap().finish().unwrap();
            let error =
                super::Target::receive(&store, &mut worker, &request, Some(empty)).unwrap_err();
            assert_eq!(error.code, 125);
            let id = if reindex { 1 } else { 2 };
            assert!(store
                .read_transaction(&mut worker, |tx| tx.get("db", "sink", &id.into()))
                .unwrap()
                .is_some());
        }
    }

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
