//! View definitions and collection options change in durable catalog transactions.
use super::*;

impl Context {
    pub(super) fn create_namespace(&mut self, command: &Document) -> Result<Document> {
        self.create_with_uuid(command, None, false)
    }

    pub(super) fn create_with_uuid(
        &mut self,
        command: &Document,
        uuid: Option<bson::Uuid>,
        report_existing: bool,
    ) -> Result<Document> {
        let series = command
            .get("timeseries")
            .filter(|v| !matches!(v, Bson::Null | Bson::Undefined))
            .map(crate::timeseries::Series::parse)
            .transpose()?;
        let fields = &[
            "create",
            "timeseries",
            "capped",
            "size",
            "max",
            "autoIndexId",
            "idIndex",
            "storageEngine",
            "indexOptionDefaults",
            "clusteredIndex",
            "expireAfterSeconds",
            "collation",
            "viewOn",
            "pipeline",
            "writeConcern",
            "maxTimeMS",
            "validator",
            "validationLevel",
            "validationAction",
            crate::collection_validation_options::IMAGES,
        ];
        if series.is_some() {
            let mut allowed = fields.to_vec();
            allowed.extend_from_slice(crate::timeseries::create::EXTRA_FIELDS);
            crate::ddl_request::fields(command, "create", &allowed)?;
        } else {
            crate::ddl_request::fields(command, "create", fields)?;
        }
        let collection = crate::ddl_request::collection(command, "create")?;
        let deadline = crate::read_metadata::deadline(command)?;
        crate::operation::set_deadline(deadline);
        crate::session_cache::check_interrupt()?;
        let options = crate::view::Options::parse(command, "create")?;
        let mut validation = crate::collection_validation_options::Options::default();
        let mut id_index = None;
        let mut routed_index = None;
        let mut routed_collation = None;
        let strict = command.get_bool("apiStrict").unwrap_or(false);
        for (field, value) in command {
            if series.is_some() && crate::timeseries::create::field(field, value, strict)? {
                continue;
            }
            if let Some(name @ ("storageEngine" | "indexOptionDefaults")) = field.as_str() {
                if matches!(value, Bson::Null | Bson::Undefined) {
                    continue;
                }
                crate::storage_options::collection(
                    name,
                    value,
                    &mut validation.storage,
                    series.is_some(),
                )?;
                if strict {
                    return Err(Error::new(
                        323,
                        "APIStrictError",
                        format!("BSON field 'create.{name}' is not allowed with apiStrict:true."),
                    ));
                }
                if options.source.is_some() {
                    return Err(crate::index_modify::invalid(format!(
                        "option not supported on a view: {name}"
                    )));
                }
                continue;
            }
            if crate::router::active() && field == "clusteredIndex" {
                routed_index = Some(crate::clustered::Index::parse(value)?);
            } else if crate::router::active()
                && field == "collation"
                && value.as_document().is_some()
            {
                routed_collation = Some(crate::collation::creation_options(
                    value.as_document().unwrap(),
                    "create.collation",
                )?);
            } else if field == "idIndex" && !matches!(value, Bson::Null | Bson::Undefined) {
                id_index = Some(value.as_document().ok_or_else(|| {
                    crate::ddl_request::wrong_type("create.idIndex", value, "object")
                })?);
            } else if !validation.capped.field(field, value, "create", strict)? {
                validation.field(field, value, "create")?;
            }
        }
        crate::session::validate(command)?;
        crate::write_concern::parse(command)?;
        let database = string(command, "$db")?;
        if crate::router::active() {
            if routed_index.is_some() {
                crate::clustered::validate_capped(&validation.capped)?;
            } else if validation.capped.enabled == Some(true) && validation.capped.size.is_none() {
                return Err(crate::index_modify::invalid(
                    "specify size:<n> when capped is true",
                ));
            }
            crate::router::register(&self.engine.store, &mut self.worker, database)?;
            if let Some(spec) = routed_collation {
                validation.collation = crate::collation::Collation::parse(&spec)?.spec().cloned();
            }
        }
        let context = self
            .engine
            .store
            .expression_context()
            .with_database(database)
            .with_api_strict(command.get_bool("apiStrict").unwrap_or(false));
        if options.source.is_none()
            && validation.clustered.index.is_none()
            && routed_index.is_none()
        {
            validation.capped.validate()?;
        }
        if let Some(series) = series {
            if uuid.is_some() {
                return Err(Error::unsupported(
                    "cannot assign a collection UUID to a time-series view",
                ));
            }
            crate::timeseries::create::configure(
                command,
                database,
                collection,
                &series,
                &mut validation,
            )?;
            self.engine.store.transaction(&mut self.worker, |tx| {
                tx.create_timeseries(database, collection, &series, &validation, &context)
            })?;
            return Ok(doc! {"ok":1.0});
        }
        if crate::timeseries::is_bucket(collection) {
            return Err(crate::timeseries::reserved());
        }
        validation.validate_images(database)?;
        if options.source.is_some() && validation.images == Some(true) {
            return Err(crate::index_modify::invalid(
                "option not supported on a view: changeStreamPreAndPostImages",
            ));
        }
        if let Some(spec) = id_index {
            validation.identifier_version = Some(crate::index_spec::identifier::create(
                spec,
                options.source.is_some(),
                validation.capped.auto_index.is_some(),
                validation.collation.as_ref(),
            )?);
        }
        if let Some(index) = routed_index {
            index.apply(&mut validation.clustered, options.source.is_some())?;
        }
        validation.clustered.validate_create(
            &validation.capped,
            options.source.is_some(),
            id_index.is_some(),
        )?;
        if let Some(source) = options.source {
            if uuid.is_some() {
                return Err(Error::unsupported(
                    "cannot assign a collection UUID to a view",
                ));
            }
            let definition = crate::view::Definition {
                name: collection.into(),
                source,
                pipeline: options.pipeline.unwrap_or_default(),
                collation: validation.collation,
            };
            // Catalog creation commits before definition validation on MongoDB.
            self.engine.store.transaction(&mut self.worker, |tx| {
                tx.create_collection(database, "system.views")
            })?;
            definition.validate_source()?;
            definition.validate_pipeline(database, &context)?;
            self.engine.store.transaction(&mut self.worker, |tx| {
                tx.create_view(
                    database,
                    &definition,
                    command.get_document("collation").ok(),
                )
            })?;
        } else {
            if validation.capped.auto_index == Some(false) {
                if database == "local" {
                    return Err(Error::unsupported(
                        "collections without an _id index are not supported",
                    ));
                }
                return Err(Error::new(50001,"Location50001",format!("autoIndexId:false is not allowed for collection {database}.{collection} because it can be replicated")));
            }
            self.engine.store.transaction(&mut self.worker, |tx| {
                if let Some(view) = tx.view_definition(database, collection)? {
                    return view.equivalent(database, None, None);
                }
                if let Some(uuid) = uuid {
                    tx.restore_collection(database, collection, uuid, &validation, &context)
                } else {
                    if report_existing
                        && tx.collection_read_identity(database, collection)?.is_some()
                    {
                        return Err(Error::new(
                            48,
                            "NamespaceExists",
                            "collection already exists",
                        ));
                    }
                    tx.create_validated_collection(database, collection, &validation, &context)
                }
            })?;
        }
        if validation.capped.auto_index.is_some() {
            return Ok(doc! {"note":crate::capped::INDEX_NOTE,"ok":1.0});
        }
        Ok(doc! {"ok":1.0})
    }

    pub(super) fn modify_namespace(&mut self, command: &Document) -> Result<Document> {
        // mongos handles help before forwarding the typed command. A
        // member parses its IDL fields and namespace before returning help.
        let routed = crate::router::active();
        let help = crate::distinct::help_requested(command)?;
        if routed {
            crate::write_concern::parse(command)?;
            if help {
                return Ok(doc! {"help":"help for: collMod no help defined","ok":1.0});
            }
            crate::operation::set_deadline(crate::read_metadata::deadline(command)?);
            crate::read_metadata::local_concern(command, "collMod", None)?;
            if command.get_str("$db") == Ok("local") {
                return Err(crate::router::local_error());
            }
        }
        let request = crate::index_modify::Request::parse(command)?;
        let collection = crate::ddl_request::collection(command, "collMod")?;
        if help {
            crate::session::validate(command)?;
            return Ok(
                doc! {"help":format!("help for: collMod {}",crate::index_modify::HELP),"ok":1.0},
            );
        }
        if !routed {
            crate::operation::set_deadline(crate::read_metadata::deadline(command)?);
            crate::read_metadata::local_concern(command, "collMod", None)?;
        }
        crate::session_cache::check_interrupt()?;
        crate::session::validate(command)?;
        if !routed {
            crate::write_concern::parse(command)?;
        }
        let database = string(command, "$db")?;
        if collection.starts_with(crate::timeseries::PREFIX) {
            return Err(Error::new(73, "InvalidNamespace", "collMod on a time-series collection's underlying buckets collection is not supported."));
        }
        request.validate_mode()?;
        request.validation.validate_images(database)?;
        if crate::router::active() {
            self.engine.store.transaction(&mut self.worker, |tx| {
                tx.require_routed_database(database)?;
                tx.start_coll_mod(database, collection)
            })?;
        }
        let context = self
            .engine
            .store
            .expression_context()
            .with_database(database)
            .with_api_strict(command.get_bool("apiStrict").unwrap_or(false));
        self.engine.store.transaction(&mut self.worker, |tx| {
            tx.require_routed_database(database)?;
            let Some(mut definition) = tx.view_definition(database, collection)? else {
                return tx.modify_collection(database, collection, &request);
            };
            if let Some(reply) = tx.modify_timeseries(database, &definition, &request)? {
                return Ok(reply);
            }
            if request.series.is_some() {
                return Err(crate::index_modify::invalid(
                    "option only supported on a time-series collection: timeseries",
                ));
            }
            if request
                .index
                .as_ref()
                .is_some_and(|change| change.unique == Some(true))
            {
                return Err(Error::new(
                    166,
                    "CommandNotSupportedOnView",
                    format!("Namespace {database}.{collection} is a view, not a collection"),
                ));
            }
            if request.index.is_some() {
                return Err(crate::index_modify::invalid(
                    "option not supported on a view: index",
                ));
            }
            if let Some(field) = request.validation.first() {
                return Err(crate::index_modify::invalid(format!(
                    "option not supported on a view: {field}"
                )));
            }
            if let Some(source) = request.view.source {
                definition.source = source;
            }
            if let Some(pipeline) = request.view.pipeline {
                definition.pipeline = pipeline;
            }
            definition.validate_source()?;
            definition.validate_pipeline(database, &context)?;
            tx.modify_view(database, &definition)?;
            Ok(doc! {"ok":1.0})
        })
    }

    pub(super) fn find_view(
        &mut self,
        command: &Document,
        explain: Option<&crate::explain::Request>,
    ) -> Result<Document> {
        let unsupported = |name: &str| {
            Error::new(
                168,
                "InvalidPipelineOperator",
                format!("Option {name} not supported in aggregation."),
            )
        };
        for field in ["min", "max"] {
            if command
                .get_document(field)
                .is_ok_and(|value| !value.is_empty())
            {
                return Err(unsupported(field));
            }
        }
        for field in [
            "returnKey",
            "showRecordId",
            "tailable",
            "noCursorTimeout",
            "allowPartialResults",
        ] {
            if command.get_bool(field).unwrap_or(false) {
                return Err(if field == "tailable" {
                    Error::new(
                        168,
                        "InvalidPipelineOperator",
                        "Tailable cursors are not supported in aggregation.",
                    )
                } else {
                    unsupported(field)
                });
            }
        }
        let limit = find_count(command, "limit", 0)?;
        let single = command.get_bool("singleBatch").unwrap_or(false);
        if single && limit != 1 {
            return Err(unsupported("singleBatch"));
        }
        let mut pipeline: Vec<Bson> = Vec::new();
        if let Ok(filter) = command.get_document("filter") {
            if !filter.is_empty() {
                pipeline.push(doc! {"$match":filter}.into());
            }
        }
        let mut natural = None;
        if let Ok(sort) = command.get_document("sort") {
            if sort.contains_key("$natural") {
                natural = Some(sort.clone());
            } else if !sort.is_empty() {
                pipeline.push(doc! {"$sort":sort}.into());
            }
        }
        let skip = find_count(command, "skip", 0)?;
        if skip != 0 {
            pipeline.push(doc! {"$skip":skip as i64}.into());
        }
        if limit != 0 {
            pipeline.push(doc! {"$limit":limit as i64}.into());
        }
        if let Ok(projection) = command.get_document("projection") {
            if !projection.is_empty() {
                pipeline.push(doc! {"$project":projection}.into());
            }
        }
        let mut batch = find_count(command, "batchSize", 101)?;
        if single && batch == 1 {
            batch = 2;
        }
        let mut aggregate = doc! {"aggregate":string(command,"find")?,"pipeline":pipeline,"cursor":{"batchSize":batch as i64}};
        for (key, value) in command {
            if !matches!(
                key.as_str(),
                Some(
                    "find"
                        | "filter"
                        | "sort"
                        | "skip"
                        | "limit"
                        | "projection"
                        | "batchSize"
                        | "singleBatch"
                        | "min"
                        | "max"
                        | "returnKey"
                        | "showRecordId"
                        | "tailable"
                        | "awaitData"
                        | "noCursorTimeout"
                        | "allowPartialResults"
                        | "oplogReplay"
                )
            ) {
                aggregate.insert(key.clone(), value.clone());
            }
        }
        if let Some(natural) = natural {
            aggregate.insert("hint", natural);
        }
        self.aggregate(&aggregate, None, explain)
    }
}

/// The view resolver submits a fresh aggregate command. The wire response
/// describes the physical namespace and the expanded, unoptimized pipeline.
pub(super) fn expanded_explain(
    request: &crate::explain::Request,
    aggregate: &Document,
    collection: &str,
    prefix: &[Bson],
) -> Result<crate::explain::Request> {
    let find = request.command.contains_key("find");
    let distinct = request.command.contains_key("distinct");
    let count = request.command.contains_key("count");
    let mut pipeline = prefix.to_vec();
    pipeline.extend_from_slice(aggregate.get_array("pipeline").unwrap());
    let mut command = doc! {"aggregate":collection,"pipeline":pipeline,"cursor":{}};
    if let Ok(value) = aggregate.get_bool("allowDiskUse") {
        command.insert("allowDiskUse", value);
    }
    if let Some(value) = aggregate.get("maxTimeMS") {
        if let Some(ms) =
            crate::key::numeric_i64(value)?.filter(|ms| !(find || distinct || count) || *ms != 0)
        {
            command.insert("maxTimeMS", ms);
        }
    }
    if let Ok(value) = aggregate.get_bool("bypassDocumentValidation") {
        command.insert("bypassDocumentValidation", value);
    }
    if let Ok(value) = aggregate.get_document("readConcern") {
        if !(count || distinct) || !value.is_empty() {
            command.insert("readConcern", value);
        }
    }
    command.insert("collation", crate::collation::description());
    match aggregate.get("hint") {
        Some(Bson::Document(spec)) if !spec.is_empty() => {
            command.insert("hint", spec);
        }
        Some(value) if value.as_string_bytes().is_some() => {
            command.insert("hint", doc! {"$hint":value});
        }
        _ => (),
    }
    if find || distinct {
        command.insert("querySettings", doc! {});
    }
    if let Ok(value) = aggregate.get_document("let") {
        command.insert("let", value);
    }
    Ok(crate::explain::Request {
        command,
        verbosity: request.verbosity,
        nested: request.nested,
        deadline: request.deadline,
        help: false,
        metadata: request.metadata.clone(),
    })
}

// Parse view-conversion options in command field order, before query parsing.
pub(super) fn is_find_field(key: &bson::FieldName) -> bool {
    key.as_str().is_some_and(|name| {
        matches!(
            name,
            "min"
                | "max"
                | "returnKey"
                | "showRecordId"
                | "noCursorTimeout"
                | "allowPartialResults"
                | "tailable"
                | "awaitData"
                | "oplogReplay"
        )
    })
}

pub(super) fn find_field(command: &Document, key: &bson::FieldName, value: &Bson) -> Result<bool> {
    let Some(name) = key.as_str() else {
        return Ok(false);
    };
    let extra = is_find_field(key);
    if extra && name != "allowPartialResults" && command.get_bool("apiStrict").unwrap_or(false) {
        return Err(Error::new(
            323,
            "APIStrictError",
            format!("BSON field 'FindCommandRequest.{name}' is not allowed with apiStrict:true."),
        ));
    }
    if matches!(name, "min" | "max") {
        if !matches!(value, Bson::Document(_)) {
            return Err(Error::new(
                14,
                "TypeMismatch",
                format!("Expected field {name}to be of type object"),
            ));
        }
    } else if name == "oplogReplay" {
        if !matches!(value, Bson::Boolean(_)) {
            return Err(Error::new(
                14,
                "TypeMismatch",
                "Expected field oplogReplayto be of type object",
            ));
        }
    } else if extra || matches!(name, "singleBatch" | "allowDiskUse") {
        if !matches!(value, Bson::Boolean(_)) {
            return Err(Error::new(
                14,
                "TypeMismatch",
                format!(
                    "Field '{name}' should be a boolean value, but found: {}",
                    command::bson_type_name(value)
                ),
            ));
        }
    } else if matches!(name, "skip" | "limit" | "batchSize") {
        if let Some(value) = crate::key::numeric_i64(value)? {
            if value < 0 {
                return Err(Error::bad_value(format!(
                    "BSON field '{name}' value must be >= 0, actual value '{value}'"
                )));
            }
        }
    }
    Ok(extra)
}

pub(super) fn validate_find_options(command: &Document) -> Result<()> {
    if let (Ok(min), Ok(max)) = (command.get_document("min"), command.get_document("max")) {
        if !min.is_empty() && !max.is_empty() && !min.keys().eq(max.keys()) {
            return Err(Error::new(
                51176,
                "Location51176",
                "min and max must have the same field names",
            ));
        }
    }
    let tailable = command.get_bool("tailable").unwrap_or(false);
    if command.get_bool("awaitData").unwrap_or(false) && !tailable {
        return Err(Error::new(
            9,
            "FailedToParse",
            "Cannot set 'awaitData' without also setting 'tailable'",
        ));
    }
    if tailable {
        if let Ok(sort) = command.get_document("sort") {
            if !sort.is_empty() && crate::sort::natural_direction(sort)? != Some(false) {
                return Err(Error::bad_value(
                    "cannot use tailable option with a sort other than {$natural: 1}",
                ));
            }
        }
        if command.get_bool("singleBatch").unwrap_or(false) {
            return Err(Error::bad_value(
                "cannot use tailable option with the 'singleBatch' option",
            ));
        }
    }
    Ok(())
}
